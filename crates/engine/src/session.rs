// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The session: the mailbox, what is selected, how it is viewed, the message being written, and
//! undo/redo.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use mailcraft_model::shown::{ShownIds, shown_ids};
use mailcraft_model::{AccountChoice, Address, Attachment, Category, ContentRef, Id, Importance, Mailbox, Message, RichBody};
use mailcraft_time::{Date, DateTime, Timestamp, Weekday, Zone};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::list::Row;
use crate::{CmdError, Registry};

/// Undo steps kept.
const MAX_HISTORY: usize = 100;
/// The most parts of one message looked for in the content folder when it is opened (#3255).
const MOST_LOOKED_FOR: usize = 64;

/// Most messages [`Session::keep_for_now`] holds on a device beyond its limits for a session.
pub const MOST_KEPT_FOR_NOW: usize = 5_000;

/// How long a search spends bringing the bodies of older mail into memory before it answers with
/// what it has searched (and says what it hasn't).
const SEARCH_TIME: std::time::Duration = std::time::Duration::from_secs(2);

/// How much of the HTML of bodies whose shown text isn't remembered one search reads
/// ([`Session::search_work`]): bytes, each look of a body counting once
/// (`mailcraft_model::shown::ShownBudget`). The browser's bound, which has no clock; on the
/// desktop [`SEARCH_TIME`] mostly comes first. Some 1 to 3 seconds of reading (64 MB).
// lean: one figure for every machine; measure the rate as it reads if slow machines need less.
pub const SEARCH_WORK: u64 = 64 << 20;

/// Most bytes of bodies and attachments a session keeps in its messages after bringing them in
/// ([`Session::load_where`]), beyond what the mailbox brought in when it opened: past it, what
/// was used longest ago and is safely on disk goes back to being named only (128 MB).
pub const LOADED_MAX: u64 = 128 << 20;

/// The largest calendar part (an invitation's `.ics`) read from a message: one past it is left
/// where it is, unread.
pub(crate) const MAX_CALENDAR_PART: usize = 2 << 20;

/// Messages one load looks at to let go of their content ([`Session::evict`]).
#[cfg(not(target_arch = "wasm32"))]
const EVICT_TRIES: usize = 16;

/// One part of a message whose bytes [`Session::content`] fetches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Text,
    Html,
    /// The words the sender hid (`Message::hidden_text`).
    Hidden,
    /// An attachment, by its index in `Message::attachments`.
    Attachment(usize),
    /// The bytes a Digitally signed or Encrypted message came as (`Message::original`, #30).
    Original,
    /// The header lines nothing reads by name (`Message::header_block`, HS), as it keeps them.
    Headers,
}

/// The part of the app in front: mail, calendar, people or tasks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Module {
    #[default]
    Mail,
    Calendar,
    People,
    Tasks,
    /// Proddyt Labs fork: the notes (Google Keep's, and those from a .pst file).
    Notes,
}

impl Module {
    pub const ALL: [Module; 5] = [Module::Mail, Module::Calendar, Module::People, Module::Tasks, Module::Notes];

    pub fn label(self) -> &'static str {
        match self {
            Module::Mail => "Mail",
            Module::Calendar => "Calendar",
            Module::People => "People",
            Module::Tasks => "Tasks",
            Module::Notes => "Notes",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortBy {
    #[default]
    Date,
    From,
    Subject,
    Size,
    Importance,
    Categories,
    Attachments,
    Flag,
    /// Unread mail against read mail (#2828).
    Read,
}

impl SortBy {
    pub const ALL: [SortBy; 9] = [
        SortBy::Date,
        SortBy::From,
        SortBy::Subject,
        SortBy::Size,
        SortBy::Importance,
        SortBy::Categories,
        SortBy::Attachments,
        SortBy::Flag,
        SortBy::Read,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortBy::Date => "Date",
            SortBy::From => "From",
            SortBy::Subject => "Subject",
            SortBy::Size => "Size",
            SortBy::Importance => "Importance",
            SortBy::Categories => "Categories",
            SortBy::Attachments => "Attachments",
            SortBy::Flag => "Flag",
            SortBy::Read => "Read",
        }
    }

    /// The kind a group of a list arranged this way is kept under when it is collapsed (#2289):
    /// a sender's group and a subject's of the same name are two groups.
    pub(crate) fn group_kind(self) -> &'static str {
        match self {
            SortBy::Date => "date",
            SortBy::From => "from",
            SortBy::Subject => "subject",
            SortBy::Size => "size",
            SortBy::Importance => "importance",
            SortBy::Categories => "categories",
            SortBy::Attachments => "attachments",
            SortBy::Flag => "flag",
            SortBy::Read => "read",
        }
    }

    /// Whether a list arranged this way starts at the top of the scale until it is turned over:
    /// the newest, the largest, the most important, the unread. Senders, subjects and categories
    /// start at A.
    pub fn starts_high(self) -> bool {
        !matches!(self, SortBy::From | SortBy::Subject | SortBy::Categories)
    }
}

/// How the contact list is arranged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PeopleSort {
    /// A to Z by the name each is filed as, favourites first, under their first letters.
    Name,
    /// A to Z by first name, as the names are shown ("Aisha Rahman" under A), favourites first,
    /// under their first letters (#1702).
    #[default]
    FirstName,
    /// A to Z by the categories each carries, those with none first, then by name.
    Categories,
}

impl PeopleSort {
    pub const ALL: [PeopleSort; 3] = [PeopleSort::Name, PeopleSort::FirstName, PeopleSort::Categories];

    pub fn label(self) -> &'static str {
        match self {
            PeopleSort::Name => "Name",
            PeopleSort::FirstName => "First Name",
            PeopleSort::Categories => "Categories",
        }
    }
}

/// How the task list is arranged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskSort {
    /// By when each is due, under Overdue, Today, Tomorrow and the like.
    #[default]
    DueDate,
    /// Under each of its categories, those with none first, then by when each is due.
    Categories,
}

impl TaskSort {
    pub const ALL: [TaskSort; 2] = [TaskSort::DueDate, TaskSort::Categories];

    pub fn label(self) -> &'static str {
        match self {
            TaskSort::DueDate => "Due Date",
            TaskSort::Categories => "Categories",
        }
    }
}

/// What the message list is narrowed to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Filter {
    #[default]
    All,
    Unread,
    Flagged,
    Attachments,
    ToMe,
}

impl Filter {
    pub const ALL: [Filter; 5] = [Filter::All, Filter::Unread, Filter::Flagged, Filter::Attachments, Filter::ToMe];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Unread => "Unread",
            Filter::Flagged => "Flagged",
            Filter::Attachments => "Has Attachments",
            Filter::ToMe => "To Me",
        }
    }
}

/// Where a search looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    /// The folder in view.
    #[default]
    Folder,
    /// The folder in view and every folder under it (#493).
    Subfolders,
    /// Every folder of the account in view, except Deleted Items, Junk and their subfolders; a
    /// shared mailbox is an account of its own (#493).
    Mailbox,
    /// Every folder of every account, except Deleted Items and Junk.
    Everywhere,
}

/// Where the reading pane sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Pane {
    #[default]
    Right,
    Bottom,
    Off,
}

/// Which message is selected after the one selected leaves the list (Archive, Delete, Move…;
/// File › Options › Mail, #1604): the list's rows, whatever it is sorted by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AfterRemoval {
    /// The row that takes its place, the one below.
    Below,
    /// The nearest row above it.
    Above,
    /// The way the keyboard last went through the list: above after Up, below after Down, and
    /// below when the keyboard has not moved since the list was clicked or changed
    /// ([`Selection::heading`]). The default: it is "below" until the owner goes up the list.
    #[default]
    Heading,
}

/// Which way the keyboard last went through the message list, and where to: the row it came to,
/// in which list, sorted how. It is the list's heading while the focus stays on that row of that
/// list: a click elsewhere, another folder, tab or search, or another sort leave none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Heading {
    /// `Below` going down, `Above` going up.
    way: AfterRemoval,
    row: (Id, u16),
    list: ListOf,
    sort: (SortBy, bool, bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CalView {
    Day,
    WorkWeek,
    #[default]
    Week,
    Month,
}

impl CalView {
    pub const ALL: [CalView; 4] = [CalView::Day, CalView::WorkWeek, CalView::Week, CalView::Month];

    pub fn label(self) -> &'static str {
        match self {
            CalView::Day => "Day",
            CalView::WorkWeek => "Work Week",
            CalView::Week => "Week",
            CalView::Month => "Month",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskFilter {
    #[default]
    Active,
    Today,
    Overdue,
    Completed,
    All,
}

impl TaskFilter {
    pub const ALL: [TaskFilter; 5] = [TaskFilter::Active, TaskFilter::Today, TaskFilter::Overdue, TaskFilter::Completed, TaskFilter::All];

    pub fn label(self) -> &'static str {
        match self {
            TaskFilter::Active => "Active",
            TaskFilter::Today => "Today",
            TaskFilter::Overdue => "Overdue",
            TaskFilter::Completed => "Completed",
            TaskFilter::All => "All",
        }
    }
}

/// An enum from the code commands and JSON use (`workWeek`); the first letter's case doesn't matter.
pub fn parse_enum<T: DeserializeOwned>(s: &str) -> Option<T> {
    let s = s.trim();
    let try_one = |s: String| serde_json::from_value::<T>(Value::String(s)).ok();
    try_one(s.to_string()).or_else(|| {
        let mut c = s.chars();
        let first = c.next()?;
        try_one(first.to_lowercase().chain(c).collect())
    })
}

/// The code of an enum value (`workWeek`).
pub fn enum_code<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// A further key of the list's arrangement (#2828): what mail the primary key ranks alike is
/// put in order by it, and what that ranks alike by the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortKey {
    pub by: SortBy,
    /// As [`ViewState::sort_descending`], for this key.
    pub descending: bool,
}

/// Most keys after the first one.
pub const MAX_THEN_BY: usize = 3;

/// The keys after the first, cleaned: Categories only ever leads (it groups the rows), a key
/// already used earlier adds nothing, and at most [`MAX_THEN_BY`] stay.
pub fn clean_then_by(primary: SortBy, keys: impl IntoIterator<Item = SortKey>) -> Vec<SortKey> {
    let mut out: Vec<SortKey> = Vec::new();
    for k in keys {
        if k.by != SortBy::Categories && k.by != primary && out.iter().all(|o| o.by != k.by) && out.len() < MAX_THEN_BY {
            out.push(k);
        }
    }
    out
}

/// Keys a later build saved that this one doesn't know are left out, the rest kept; ui.json
/// from before the keys existed has none.
fn lenient_then_by<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SortKey>, D::Error> {
    let v = Value::deserialize(d)?;
    let Value::Array(items) = v else { return Ok(Vec::new()) };
    Ok(items.into_iter().filter_map(|i| serde_json::from_value::<SortKey>(i).ok()).take(8).collect())
}

/// An arrangement this build doesn't know (one a later build saved in ui.json) reads as By Date,
/// so the rest of the view is kept.
fn sort_or_date<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SortBy, D::Error> {
    Ok(SortBy::deserialize(Value::deserialize(d)?).unwrap_or_default())
}

/// View state that commands change (the View tab, the navigation bar, the search box).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ViewState {
    pub module: Module,
    /// The mail folder in view.
    pub folder: Id,
    #[serde(deserialize_with = "sort_or_date")]
    pub sort: SortBy,
    /// Newest (largest, Z) first.
    pub sort_descending: bool,
    /// The keys after `sort` (#2828), most important first; none is the arrangement by one key.
    /// Cleaned by [`clean_then_by`] where it is set; the list reads it with `sort`'s own as the
    /// primary key's.
    #[serde(deserialize_with = "lenient_then_by")]
    pub then_by: Vec<SortKey>,
    /// Show messages grouped into conversations.
    pub conversations: bool,
    /// The conversations opened in the list (#503), each by its account and its key
    /// ([`Session::threads`], #795): their messages are listed under their rows. Another folder, tab
    /// or search starts with all of them closed. Not kept with the view's settings, which would
    /// write subjects of mail into them.
    #[serde(skip)]
    pub open: Vec<(Id, mailcraft_model::ThreadKey)>,
    pub filter: Filter,
    /// The Gmail category of the folder in view the list shows (#911): that Inbox's mail Gmail
    /// put in it. Only while that folder is in view (`folder.select` with `gmail`); `None` for
    /// the whole folder. Not kept between sessions: the window opens on the whole folder.
    #[serde(skip)]
    pub gmail: Option<(Id, mailcraft_model::GmailCategory)>,
    /// Gmail's categories as a row of tabs above a Gmail Inbox's list, in place of the five
    /// folders under it in the folder pane (#911; `view.gmailCategories`). Off: as folders.
    pub gmail_tabs: bool,
    /// Every account's folder of this kind in one list (#625; `view.allAccounts`): All Inboxes and
    /// the like, over the accounts' own folders, nothing copied. Only while the folder in view is
    /// a top-level folder of that kind ([`crate::unified::of`]); `folder.select` leaves it.
    /// Kept with the view's settings, so that the window opens on it again (read leniently: a
    /// value that isn't a kind is none).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_kind")]
    pub unified: Option<mailcraft_model::FolderKind>,
    pub search: String,
    pub scope: Scope,
    pub reading_pane: Pane,
    pub folder_pane: bool,
    /// Mail's folder pane as Outlook's Folders view (`view.folders`, #2727): each folder with an
    /// icon of its kind, and under each account its calendars, contacts folders and tasks. Only
    /// with Mail in view: another module leaves it. Not kept between sessions: the window opens
    /// on Mail.
    #[serde(skip)]
    pub folder_list: bool,
    /// The switch between Mail, Calendar, People and Tasks at the foot of the pane on the left,
    /// in place of the bar of icons down the window's edge (#1174; `view.navigationBar`), so the
    /// bar's column is the window's. Where the module in view has no pane for it (Mail or the
    /// calendar with theirs hidden) the bar stays, so the switch is never out of reach. Off: the
    /// bar.
    pub nav_foot: bool,
    pub calendar: CalView,
    /// The day the calendar shows (its week or month, depending on the view).
    pub date: Date,
    /// How many days the Day view shows from `date` on (`view.days`: Alt+1…0, a drag over the
    /// date navigator); 0 and 1 are the one day.
    pub days: u8,
    /// Weeks selected in the date navigator. Zero shows the full calendar month.
    pub weeks: u8,
    /// The calendar the owner works in: where new events go (`calendar.setCurrent`). 0 for
    /// none chosen, which is the account's server calendar when there is one.
    pub in_calendar: Id,
    /// The calendars that lie over one another instead of standing side by side (`view.overlay`):
    /// those of them that are shown share one block, when there are two at least.
    pub overlay: Vec<Id>,
    /// Of the calendars that lie over one another, the one in front (`view.frontCalendar`); 0
    /// for the first of them.
    pub overlay_front: Id,
    pub people_search: String,
    pub people_sort: PeopleSort,
    pub task_filter: TaskFilter,
    pub task_sort: TaskSort,
    /// Whose tasks Tasks shows.
    pub task_account: AccountChoice,
<<<<<<< HEAD
    /// Proddyt Labs fork: Tasks shows its board (a column for each status) rather than its list
    /// (`view.taskLayout`).
    pub task_board: bool,
=======
    /// Tasks shows the tasks alone, not the To-Do List of the tasks and the flagged messages
    /// (`view.todoList`, #2369).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tasks_only: bool,
>>>>>>> upstream/main
    /// Whose contacts People shows.
    pub people_account: AccountChoice,
    /// The contacts folder of that account People shows alone (`view.peopleFolder`, #1917); none:
    /// all of its folders. Not kept between sessions: an id means another folder in another file.
    #[serde(skip)]
    pub people_folder: Option<Id>,
    /// The Exchange server account whose organisation's address list People shows in place of
    /// the contacts (`people.addressBook`, #1262); none: the contacts.
    pub people_book: Option<Id>,
}

/// [`ViewState::unified`] from saved settings: a kind of folder, or none for anything else, so a
/// damaged or newer value never loses the rest of the settings.
fn lenient_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<mailcraft_model::FolderKind>, D::Error> {
    let value = <Value as Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

impl ViewState {
    /// A valid custom row count for the month grid, or None for a full month.
    pub fn selected_weeks(&self) -> Option<i64> {
        (2..=6).contains(&self.weeks).then_some(i64::from(self.weeks))
    }

    /// How the message list is put in order: by what, which way, and in conversations or not.
    pub(crate) fn order(&self) -> (SortBy, bool, bool) {
        (self.sort, self.sort_descending, self.conversations)
    }
}

impl Default for ViewState {
    fn default() -> Self {
        ViewState {
            module: Module::Mail,
            folder: 0,
            sort: SortBy::Date,
            sort_descending: true,
            then_by: Vec::new(),
            conversations: false,
            open: Vec::new(),
            filter: Filter::All,
            gmail: None,
            gmail_tabs: false,
            unified: None,
            search: String::new(),
            scope: Scope::Folder,
            reading_pane: Pane::Right,
            folder_pane: true,
            folder_list: false,
            nav_foot: false,
            calendar: CalView::Week,
            date: Date::default(),
            days: 0,
            weeks: 0,
            in_calendar: 0,
            overlay: Vec::new(),
            overlay_front: 0,
            people_search: String::new(),
            people_sort: PeopleSort::default(),
            task_filter: TaskFilter::Active,
            task_sort: TaskSort::DueDate,
            task_account: AccountChoice::All,
            tasks_only: false,
            people_account: AccountChoice::All,
<<<<<<< HEAD
            task_board: false,
=======
            people_folder: None,
            people_book: None,
>>>>>>> upstream/main
        }
    }
}

/// What the message list draws selected (#503): what Delete and Move take, by the rows that show
/// it ([`Session::drawn`]).
#[derive(Debug, Default)]
pub struct Drawn {
    /// The selected messages.
    messages: HashSet<Id>,
    /// The conversations' rows picked as the conversation ([`Session::picked_whole`]).
    whole: HashSet<Id>,
    /// What Delete takes, while a conversation is open ([`Session::acting_on_in`]).
    taken: HashSet<Id>,
}

impl Drawn {
    /// Whether `row` is drawn selected: a conversation's row when its message is selected, and,
    /// while it is open, only when it was picked as the conversation; under an open conversation,
    /// each row whose message is taken: the row's own when the row was picked, and any picked
    /// itself. A collapsed group's row (#929) when it is the row selected: it stands for itself
    /// and never for its group, and no command acts on it ([`Session::acting_on`]).
    pub fn shows(&self, row: &Row) -> bool {
        match row.under {
            None if row.folded.is_some() => self.messages.contains(&row.id),
            None => (!row.open && self.messages.contains(&row.id)) || self.whole.contains(&row.id),
            Some(_) => self.taken.contains(&row.id),
        }
    }
}

/// Most distinct calendar occurrences kept in a selection or accepted by one batch command.
pub const MAX_SELECTED_EVENTS: usize = 200;

/// A calendar item: a whole nonrepeating event, or one occurrence of a series.
///
/// `day` is the intrinsic [`mailcraft_model::Occurrence::day`] key, not the displayed start
/// date. The legacy [`Selection::event_day`] remains the displayed date of the focused item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedEvent {
    pub id: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<Date>,
}

/// The calendar's part of a [`Selection`], as it was last put right
/// ([`Session::normalize_calendar_selection`]).
#[derive(Clone, Debug, PartialEq, Eq)]
struct CalendarFocus {
    event: Option<Id>,
    event_day: Option<Date>,
    events: Vec<SelectedEvent>,
}

impl CalendarFocus {
    fn of(sel: &Selection) -> Self {
        Self { event: sel.event, event_day: sel.event_day, events: sel.events.clone() }
    }

    /// Whether `sel`'s calendar part is this one.
    fn is(&self, sel: &Selection) -> bool {
        self.event == sel.event && self.event_day == sel.event_day && self.events == sel.events
    }
}

/// What is selected in each module.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Selection {
    /// Selected messages; the last one is the one the reading pane shows.
    pub messages: Vec<Id>,
    pub contact: Option<Id>,
    pub event: Option<Id>,
    /// The day of the selected occurrence, for an event that repeats.
    pub event_day: Option<Date>,
    /// Distinct calendar items in selection order; the last remaining item has the focus.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<SelectedEvent>,
    pub task: Option<Id>,
    /// The flagged message selected in the To-Do List (`todo.select`, #2369): the details pane shows
    /// it in place of a task.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo_message: Option<Id>,
    /// Which of the focused message's rows has the focus, for a message the list shows more than
    /// once (arranged by categories, under each of its categories): the message and the row's
    /// [`copy`](crate::list::Row::copy).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_row: Option<(Id, u16)>,
    /// The row a range (Shift-click) runs from: the message and the row's copy, for one listed
    /// under several categories.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_row: Option<(Id, u16)>,
    /// The selected messages that were selected by their conversation's row, in conversation
    /// view (#503): each stands for every message of that row, which Delete and Move take with it
    /// ([`Session::acting_on`]). One selected by its own row, under its open conversation, is not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub whole: Vec<Id>,
    /// The selected messages that were in the list while they were selected, and that list: they
    /// stay in it while they stay selected, even when they no longer match the filter or the
    /// search (read, a flag cleared), so the list doesn't change under the owner while they read
    /// or pick messages (#428). See [`Session::kept`]. Shared with the undo steps that hold it.
    #[serde(skip)]
    pub stays: Option<Arc<Stays>>,
    /// Which way the keyboard last went through the list, for File › Options › Mail › After moving
    /// or deleting › the way I was going ([`Session::heading`]). Never saved.
    #[serde(skip)]
    pub(crate) heading: Option<Heading>,
}

/// The messages the message list keeps while they are selected, and the list it keeps them in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stays {
    ids: HashSet<Id>,
    /// The selection they were taken from: one changed since keeps what it still has of them.
    selection: Vec<Id>,
    list: ListOf,
}

/// Which list a view shows: its folder, its filter, and what its search looks for and where
/// (`None` without one, whatever the scope says), in any order or grouping. The search is what
/// it looks for, not how it is typed (a space after a word), and one with nothing to look for
/// lists the folder, wherever it says to look (`list::in_view`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListOf {
    folder: Id,
    /// Every account's folder of a kind (#625).
    unified: Option<mailcraft_model::FolderKind>,
    filter: Filter,
    /// The Gmail category it shows, if any (#911).
    gmail: Option<(Id, mailcraft_model::GmailCategory)>,
    search: Option<(mailcraft_model::search::Query, Scope)>,
    /// The day, the first day of the week and the zone, for a search with dates in it:
    /// `received:today` is other messages tomorrow (#329).
    when: Option<String>,
}

impl ListOf {
    /// `when` is the day and the zone the search is made in ([`Session::list_of`]); it counts only
    /// for a search with dates in it.
    pub(crate) fn of(view: &ViewState, when: impl FnOnce() -> String) -> Self {
        let query = mailcraft_model::search::Query::parse(&view.search);
        let when = query.has_dates().then(when);
        let search = (!query.is_empty()).then_some((query, view.scope));
        ListOf { folder: view.folder, unified: view.unified, filter: view.filter, gmail: view.gmail, search, when }
    }
}

impl Stays {
    /// The messages `selection` has that `rows` lists, in the list `view` shows.
    fn take(selection: &[Id], rows: &[Row], list: &ListOf) -> Self {
        let selected: HashSet<Id> = selection.iter().copied().collect();
        let ids = rows.iter().flat_map(|r| r.members.iter()).copied().filter(|id| selected.contains(id)).collect();
        Stays::of(ids, selection, list)
    }

    /// `ids`, of `selection`, kept in the list `view` shows.
    fn of(ids: HashSet<Id>, selection: &[Id], list: &ListOf) -> Self {
        Stays { ids, selection: selection.to_vec(), list: list.clone() }
    }

    /// Whether `view` shows the list they are kept in ([`ListOf`]).
    fn is_of(&self, list: &ListOf) -> bool {
        self.list == *list
    }

    /// What is kept for `selection` in the list `view` shows.
    fn kept(&self, selection: &[Id], list: &ListOf) -> Option<Cow<'_, HashSet<Id>>> {
        if !self.is_of(list) {
            return None;
        }
        if self.selection == selection {
            return Some(Cow::Borrowed(&self.ids));
        }
        let selected: HashSet<Id> = selection.iter().copied().collect();
        Some(Cow::Owned(self.ids.iter().copied().filter(|id| selected.contains(id)).collect()))
    }

    /// After a command, and before the list is built or looked at: another folder, filter or
    /// search is a list of its own, which keeps nothing, and going back to the first one doesn't
    /// bring them back; a selection changed since keeps what it still has of them, worked out once
    /// here rather than at each look.
    fn follow(stays: &mut Option<Arc<Stays>>, selection: &[Id], list: &ListOf) {
        match stays {
            Some(st) if !st.is_of(list) => *stays = None,
            Some(st) if st.selection != selection => {
                let selected: HashSet<Id> = selection.iter().copied().collect();
                let st = Arc::make_mut(st);
                st.ids.retain(|id| selected.contains(id));
                st.selection = selection.to_vec();
            }
            _ => {}
        }
    }

    /// The list `view` shows has just been built as `rows`: the selected messages it lists stay
    /// in it too, those selected before it was shown and those that came into it since.
    fn listed(stays: &mut Option<Arc<Stays>>, selection: &[Id], rows: &[Row], list: &ListOf) {
        Stays::follow(stays, selection, list);
        // Each selected message kept already (one opened, or Select All): the rows add nothing.
        if stays.as_ref().is_some_and(|st| selection.iter().all(|id| st.ids.contains(id))) {
            return;
        }
        let now = Stays::take(selection, rows, list);
        match stays {
            Some(st) if !now.ids.is_subset(&st.ids) => Arc::make_mut(st).ids.extend(now.ids),
            Some(_) => {}
            None => *stays = Some(Arc::new(now)),
        }
    }
}

/// The message list last built ([`Session::rows`]).
struct ListCache {
    key: String,
    /// The messages it lists only because they are selected (#428).
    kept: Vec<Id>,
    /// What was kept when it was built.
    stays: Option<Arc<Stays>>,
    rows: Arc<Vec<Row>>,
    /// How many messages it looked at are not fetched whole ([`Session::unfetched_in_view`]).
    unfetched: usize,
    /// It had more texts to compare than are read in a go: how many digests there were by then.
    short: Option<usize>,
}

impl Selection {
    /// The message in the reading pane.
    pub fn focus(&self) -> Option<Id> {
        self.messages.last().copied()
    }

    /// Which of `id`'s rows a range runs from: the anchor's chosen row, else its first.
    pub fn anchor_copy(&self, id: Id) -> u16 {
        match self.anchor_row {
            Some((a, copy)) if a == id => copy,
            _ => 0,
        }
    }

    /// Which of the focused message's rows has the focus: its first unless another was chosen.
    pub fn focus_copy(&self) -> u16 {
        match self.focus_row {
            Some((id, copy)) if self.focus() == Some(id) => copy,
            _ => 0,
        }
    }

    /// Where row `copy` of message `id` is in `rows`: for a message picked as its conversation
    /// that is no longer the one on top (newer mail came, or another tab has another on top), the
    /// conversation's row, the one drawn picked, and not its own row under it (#503).
    pub fn row_in(&self, rows: &[Row], id: Id, copy: u16) -> Option<usize> {
        let at = crate::list::position_of(rows, id, copy)?;
        match rows.get(at).and_then(|r| r.under) {
            Some(head) if head != id && self.whole.contains(&id) => crate::list::position_of(rows, head, 0).or(Some(at)),
            _ => Some(at),
        }
    }

    /// Where the row the focus is on is in `rows` ([`Selection::row_in`]).
    pub fn focus_in(&self, rows: &[Row]) -> Option<usize> {
        self.focus().and_then(|id| self.row_in(rows, id, self.focus_copy()))
    }

    /// No message selected, and nothing kept for one.
    pub(crate) fn clear_messages(&mut self) {
        self.messages.clear();
        self.focus_row = None;
        self.anchor_row = None;
        self.whole.clear();
        self.stays = None;
    }

    /// Of the selected messages, only `ids` stay selected, and the rows of the focus and of a
    /// range's start with them.
    fn keep_only(&mut self, ids: &HashSet<Id>) {
        self.messages.retain(|id| ids.contains(id));
        self.focus_row = self.focus_row.filter(|(id, _)| ids.contains(id));
        self.anchor_row = self.anchor_row.filter(|(id, _)| ids.contains(id));
        self.whole.retain(|id| ids.contains(id));
    }

    /// The messages `other` has selected, with the rows and the list they have there.
    fn messages_of(&mut self, other: &Selection) {
        self.messages = other.messages.clone();
        self.focus_row = other.focus_row;
        self.anchor_row = other.anchor_row;
        self.whole = other.whole.clone();
        self.stays = other.stays.clone();
        self.heading = other.heading.clone();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComposeMode {
    #[default]
    New,
    Reply,
    ReplyAll,
    Forward,
    /// Continuing a saved draft.
    Draft,
}

/// How the message being written is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BodyFormat {
    /// HTML, with the same text as a plain-text part beside it.
    #[default]
    Html,
    /// Plain text only: the formatting stays in the message being written but is not sent.
    Plain,
}

/// The original under a reply or forward that has HTML, carried with its look but without
/// anything in it that runs, embeds or tracks (`mailcraft_html::quotable`): it goes out below the
/// owner's text and is never edited here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Quote {
    /// The original's header lines and text, for the plain-text part.
    pub text: String,
    /// The original's header lines and its HTML made fit to quote (the inside of its `<body>`,
    /// with only the elements and attributes that give it its look), for the HTML part.
    pub html: String,
    /// The original's pictures its HTML shows (`cid:`), sent with a reply or forward so the quote
    /// keeps them, and those written into it (`data:`), each made a part of its own that the quote
    /// refers to (#602). In Plain Text a reply sends none; a forward sends them all as ordinary
    /// files (#2424).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<Attachment>,
    /// It is the original of a forward, which carries all of it ([`Quote::pictures`] too) in
    /// Plain Text as well: as written, or a draft of a forward opened again (or one that doesn't
    /// say what it answers: then its pictures go rather than are lost).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forward: bool,
    /// The original was an Encrypted message as it is stored: its pictures here are decrypted, and
    /// opening one leaves a decrypted copy on disk, so the owner is asked first. Kept with the
    /// quote, so it holds after the original is deleted, whatever is in view then (#288).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
}

/// What Edit Original and Remove Original took out of the message being written (#1006): the
/// original it carried, while it is out, and the files of a forward that went with it (those the
/// original drew in its text). `added` is the pictures of a forward the text could not take,
/// put among the files while the original is out; undo takes them off again, and redo puts them
/// back. The step of the message's undo that did it puts the original back, and its redo takes
/// it out again. Not saved: [`Compose::quote_away`] is skipped when a draft is written, so a
/// field added here does not change a draft from an older build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuoteAway {
    pub quote: Option<Quote>,
    pub files: Vec<Attachment>,
    /// Pictures of a forward the text could not take, among the files while the original is out.
    pub added: Vec<Attachment>,
}

/// One step of undo in the message being written: a body edit (the text keeps the snapshot) or a
/// spelling replacement of the Subject (the whole line, before and after).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SubjectStep {
    Body,
    Subject { before: String, after: String },
}

/// Undo and redo of Subject spelling replacements, in order with body edits. Not saved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SubjectEdits {
    pub undo: Vec<SubjectStep>,
    pub redo: Vec<SubjectStep>,
    /// [`RichBody::undo_pushes`] last time body steps were lined up with [`Self::undo`].
    pub body_pushes: u64,
    /// [`RichBody::undo_len`] at that same time, after a body undo or redo has been applied.
    pub body_len: usize,
}

/// The message being written. Recipient lines are text, as typed (`Ada <ada@example.org>; bob@…`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Compose {
    /// A local signature file could not be read; the normal signature was used instead.
    #[serde(skip)]
    pub signature_file_warning: String,
    pub mode: ComposeMode,
    /// The message replied to or forwarded.
    pub source: Option<Id>,
    /// The accounts that what it holds of the mailbox comes from (0: this computer): the message
    /// it answers, forwards or opens again, the items attached to it. A draft of it saved in
    /// another account is put on that one's server as mail moved there is ([`crate::agent`]).
    #[serde(skip)]
    pub carries: std::collections::BTreeSet<Id>,
    /// It forwards `source` whole, as an attachment (#315): a Microsoft account's draft of it is
    /// made as a message of its own, not as a forward of `source`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub as_attachment: bool,
    /// The other messages it forwards, each attached whole beside `source` (#360), marked
    /// forwarded too once it has gone. Empty for every other message.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<Id>,
    /// The saved draft this message continues.
    pub draft: Option<Id>,
    /// The account it is sent from.
    pub account: Id,
    /// Which of the account's sender addresses it is from (#797), as the account keeps it; empty
    /// for the account's own address.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    /// Those of `cc` that its account's Always Cc put there (#1996), so that a change of From
    /// takes them away again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub always_cc: Vec<Address>,
    /// Direct Replies To: where replies go (the `Reply-To` line), as typed; empty for the sender.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reply_to: String,
    pub subject: String,
    /// Spelling replacements of the Subject, interleaved with body edits, newest last.
    /// Not saved. Characters typed in the Subject are undone by the field itself, not here.
    #[serde(skip)]
    pub(crate) subject_edits: SubjectEdits,
    /// What the owner writes, in rich text, with its selection and its own undo. Stored as plain
    /// text before rich text; that still reads.
    pub body: RichBody,
    /// HTML with a plain-text part, or plain text only.
    pub format: BodyFormat,
    /// The original of a reply or forward in HTML, below the owner's text. A plain-text original
    /// is quoted in the body instead, as text the owner can edit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
    /// The original Edit Original or Remove Original took out, for undo to put back (#1006).
    #[serde(skip)]
    pub quote_away: QuoteAway,
    pub attachments: Vec<Attachment>,
    pub importance: Importance,
    /// Request a Read Receipt: the message asks for one, to its sender (`compose.readReceipt`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub read_receipt: bool,
    /// Request a Delivery Receipt: the message asks to be told when it reaches the recipient's
    /// mailbox (`compose.deliveryReceipt`). Off until the owner asks.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub delivery_receipt: bool,
    /// Sign (`compose.sign`, #30 R16a): `None` while the owner hasn't set it for this message,
    /// and the account's Always add a Digital signature holds, as it stands at Send.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign: Option<bool>,
    /// Encrypt (`compose.encrypt`, #30 R16a): `None` while the owner hasn't set it for this
    /// message, and the account's Encrypt when every recipient has a key holds, as it stands at
    /// Send. On for a reply to an Encrypted message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypt: Option<bool>,
    /// What the last save of it as a draft kept (#30 part 7), when it was to be Encrypted:
    /// `Some(true)` Encrypted to the owner's own key (it can't be opened to edit until MailCraft
    /// decrypts), `Some(false)` on this computer only, as written, because it couldn't be. Not kept.
    #[serde(skip)]
    pub draft_sealed: Option<bool>,
    /// What became of a copy of it a server had in the clear, when a save with Encrypt on dealt
    /// with one (#30 part 7): `Some(true)` it is being deleted there, as a discarded draft is;
    /// `Some(false)` it was left there ([`Compose::agent_changed`]) or couldn't be taken out here, and it is
    /// still there, in Drafts. Not kept.
    #[serde(skip)]
    pub clear_copy_deleted: Option<bool>,
    /// The message it answers names people only inside its encryption whom this reply leaves out
    /// ([`Session::note_names_left_out`], #1520): the window says so, without their names. Not kept,
    /// and told to no command.
    #[serde(skip)]
    pub names_left_out: bool,
    /// The draft it was opened from is an earlier version, from its server
    /// ([`mailcraft_model::sync::ServerDraft::earlier`]): the window says so. Not kept.
    #[serde(skip)]
    pub earlier_draft: bool,
    /// The message it was opened from is held because it came with a mailbox file
    /// ([`crate::cmd::from_file`]): sending it lets that go, whatever became of that message.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub came_with_file: bool,
    /// The message it was opened from, or is sent again from, came with a mailbox file, held or not, and
    /// the owner hasn't let that one go ([`mailcraft_model::Mailbox::came_unasked`]): nobody but the owner
    /// sends it, and a draft saved of it is such a message as well.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unasked: bool,
    /// Delay Delivery (#950, `compose.delay`): the message is not sent before this time (seconds
    /// since 1970). A time that has passed by the time of Send is no delay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_at: Option<i64>,
    pub in_reply_to: String,
    pub references: Vec<String>,
    /// The signature put in the body (its paragraphs are marked there): which one, how it lays
    /// out its first picture, and the pictures it carries. `None` when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<InsertedSignature>,
    /// The message has no signature because the account it is from has none, from the start or
    /// since its From changed: a change of From to an account with one puts that one in.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub signature_left_out: bool,
    /// A reply or forward with its original in the text (started so with a plain-text original,
    /// while the owner's setting said to quote it, or made so by Edit Original): the From line written under that original's
    /// opening line, which tells that opening line from one the owner wrote or pasted (an
    /// original quoted inside it comes after it). A signature put in later goes above it. In any
    /// other message, such a line is the owner's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_in_text: Option<String>,
    /// The lines of that original as they went in, which tell it from a copy of its first lines in
    /// the owner's text. (Not written anywhere: without it, the first such lines are taken.)
    #[serde(skip)]
    pub(crate) original_lines: Option<std::sync::Arc<[String]>>,
    /// The pictures put in the text with Insert › Pictures (#547): the text has a picture run for
    /// each it shows (ids from `mailcraft_model::pictures::FIRST_ID`). Those the text no longer
    /// shows stay until a cap needs the room, so that undo can bring one back; none is sent then.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<mailcraft_model::signature::Picture>,
    /// Reopened inline pictures that still go as files when sent in Plain Text.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) pictures_as_files: BTreeSet<u32>,
    /// How many ids `pictures` have been given, so that none is given twice.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub picture_seq: u32,
    /// Follow Up (#948): remind me if nobody replies, once it has gone (`compose.followUp`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<crate::cmd::followup::FollowUpPlan>,
    /// Changed since it was opened or last saved.
    pub dirty: bool,
    /// The owner, not only an agent, changed it since it was opened (#494): an agent asks the
    /// owner before it closes the message or puts another in its place, saved or not, until it
    /// is closed. Never read from a file: only [`Session::run`] sets it.
    #[serde(skip)]
    pub owner_changed: bool,
    /// An agent or a script started this message (#1584). Save Draft keeps that on the draft, so
    /// opening it later still leaves the original. Never read from a file.
    #[serde(skip)]
    pub agent_started: bool,
    /// An agent not allowed `delete` changed it since it was opened, and the owner, or an agent
    /// allowed that, hasn't turned Encrypt on since: a save leaves the copy a server has of its
    /// draft where it is. Never read from a file: only [`Session::run`] sets it.
    #[serde(skip)]
    pub agent_changed: bool,
    /// It is in Drafts only because it was saved in the background (`compose.saveDraft` with
    /// `background`) and wasn't a draft when it was opened (#286): closing it with `discard`
    /// (Don't Save) takes that copy out of Drafts again. A draft opened from Drafts never is.
    #[serde(skip)]
    pub autosaved: bool,
    /// Begun with something written in it through the control channel (`mail.new` with a subject
    /// and a body), and by whom, until it is saved ([`Session::note_begun`], #3298): whatever
    /// closes it keeps it as it keeps one with changes, unless an agent closes one an agent began.
    #[serde(skip)]
    pub begun: Option<crate::composing::BegunBy>,
    /// Which message being written this is, among those open at once (#286): given when it opens
    /// ([`Session::open_compose`]), never read from a file.
    #[serde(skip)]
    pub id: u64,
}

/// Who a Save Draft is for ([`Session::saving`]), which says whether the copy it makes is one
/// Don't Save takes out of Drafts again ([`Compose::autosaved`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Saving {
    /// Somebody asked for it (Save Draft, Save, closing with changes, quitting): a draft for good.
    #[default]
    Asked,
    /// The five-minute timer ([`Session::save_in_background`]): no step to undo, and a message
    /// that was no draft before is one Don't Save takes out of Drafts again.
    Background,
    /// A message put aside for another, unasked: as for the timer, a message that was no draft
    /// before is one Don't Save takes out of Drafts again.
    Unasked,
}

/// Whether an HTML signature carries embedded pictures. Asked on every redraw of a plain-text
/// draft, so the answer for the last signature is kept rather than decoding it each time.
// lean: one entry; a cache per window if several drafts with different signatures thrash it.
fn html_signature_has_pictures(html: &str) -> bool {
    static LAST: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().ok();
    if let Some((of, answer)) = last.as_ref().and_then(|l| l.as_ref())
        && of == html
    {
        return *answer;
    }
    let answer = !mailcraft_mime_model::rich::html_signature_parts(html, &|n| format!("sig-{n}@draft.invalid")).1.is_empty();
    if let Some(last) = last.as_mut() {
        **last = Some((html.to_string(), answer));
    }
    answer
}

impl Compose {
    /// Pictures still referenced by the text, including signature and quoted pictures; deleted pictures
    /// retained only for Undo do not count.
    pub fn has_pictures(&self) -> bool {
        self.has_pictures_in_text(false)
    }

    /// Whether Plain Text omits any pictures instead of sending them as files.
    pub fn omits_pictures_in_plain_text(&self) -> bool {
        self.has_pictures_in_text(true)
    }

    fn has_pictures_in_text(&self, only_omitted: bool) -> bool {
        let held = self.body.text().pictures();
        self.quote.as_ref().is_some_and(|q| !q.pictures.is_empty() && (!only_omitted || !q.forward))
            || self.pictures.iter().any(|p| held.contains(&p.id) && (!only_omitted || !self.pictures_as_files.contains(&p.id)))
            || self.signature.as_ref().is_some_and(|s| s.pictures.iter().any(|p| held.contains(&p.id)))
            || self
                .signature_html()
                .is_some_and(|html| self.signature.as_ref().is_some_and(|s| !s.parts.is_empty()) || html_signature_has_pictures(html))
    }

    /// Whether the signature in the message is still the one that went in.
    pub fn signature_unedited(&self) -> bool {
        self.signature.as_ref().is_some_and(|inserted| self.body.text().signature().as_ref() == Some(&inserted.text))
    }

    /// The owner's own HTML of the signature, while that is what goes out: an HTML signature
    /// that is unedited and not chosen to be edited as text.
    pub fn signature_html(&self) -> Option<&str> {
        let inserted = self.signature.as_ref().filter(|i| !i.as_text)?;
        inserted.html.as_deref().filter(|_| self.signature_unedited())
    }

    /// The owner's own HTML of the signature while the composer shows it as it goes out, under
    /// the text and out of the keyboard's reach: an HTML message that ends with it, with text
    /// before it.
    pub fn signature_html_shown(&self) -> Option<&str> {
        let paragraphs = self.body.text().paragraphs();
        let ends = paragraphs.first().is_some_and(|p| !p.signature) && paragraphs.last().is_some_and(|p| p.signature);
        self.signature_html().filter(|_| self.format == BodyFormat::Html && ends)
    }

    /// Take the caret and the selection out of a signature shown as it goes out, to the end of
    /// the owner's text before it, so that typing never edits what isn't shown (#614).
    pub fn keep_out_of_signature(&mut self) {
        if self.signature_html_shown().is_none() {
            return;
        }
        let Some(end) = self.body.text().signature_start().map(|s| s.saturating_sub(1)) else { return };
        let sel = self.body.selection();
        if sel.anchor.max(sel.head) > end {
            // Within the text: `end` is before the signature.
            let _ = self.body.select(sel.anchor.min(end), sel.head.min(end));
        }
    }
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn is_zero_u8(n: &u8) -> bool {
    *n == 0
}

/// The signature in a message being written (R4.5): what went in, so that it can be told whether
/// the owner has edited it, and the pictures it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InsertedSignature {
    pub name: String,
    pub layout: mailcraft_model::signature::Layout,
    pub pictures: Vec<mailcraft_model::signature::Picture>,
    /// Inline parts of an unchanged HTML signature restored from a draft. Kept apart from
    /// editable body pictures so its layout, dimensions and accepted image count survive.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Attachment>,
    /// Its text as it went in.
    pub text: mailcraft_model::RichText,
    /// The owner's own HTML, for an HTML signature: what goes out while the text is unedited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// The owner chose to edit an HTML signature as text: its simpler copy is shown in the
    /// message and goes out in place of the HTML (`compose.signatureAsText`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub as_text: bool,
}

/// A signature open in File › Signatures (R4.5.3): edited as a message's body is, by the
/// same commands, until `signature.save` puts it back in the mailbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignatureEdit {
    /// The signature as it was opened (its name, layout and pictures, as they are changed);
    /// its text is `body`'s.
    pub signature: mailcraft_model::signature::Signature,
    pub body: RichBody,
    /// Changed since it was opened or last saved.
    pub dirty: bool,
    /// The last picture id given out while it is open: never given out again, since an undo step
    /// can still name a picture the text no longer holds.
    pub picture_seq: u32,
}

/// The text the editing commands work on ([`Session::doc_mut`]).
pub struct Doc<'a> {
    pub body: &'a mut RichBody,
    pub dirty: &'a mut bool,
    /// A plain-text message: no formatting.
    pub plain: bool,
}

/// How the message list says when each message came ([`Prefs::list_dates`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ListDates {
    /// As short as says it: the time today, the weekday and time this week, else the day.
    #[default]
    Auto,
    /// The whole date in numbers, always.
    Date,
    /// The whole date and the time, always.
    DateTime,
    /// The owner's own format ([`Prefs::list_date_format`]), always.
    Custom,
}

fn lenient_list_dates<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ListDates, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(ListDates::deserialize(value).unwrap_or_default())
}

fn lenient_date_format<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let usable = value.as_str().filter(|f| crate::date_format::DateFormat::parse(f).is_ok());
    Ok(usable.unwrap_or(crate::date_format::DATE_FORMAT_DEFAULT).to_string())
}

/// Preferences the engine acts on (File › Options); the front end saves them between runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    /// The optional column view, shared across mail folders.
    pub columns: crate::columns::Columns,
    /// `3:05 PM` rather than `15:05`.
    pub twelve_hour: bool,
    pub week_start: Weekday,
    /// The owner chose the clock (`file.options`); else it is the interface language's own
    /// ([`Prefs::follow_conventions`]). `None`: settings saved before this was kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_chosen: Option<bool>,
    /// How the message list says when each message came (#2868). One this program doesn't know
    /// reads as [`ListDates::Auto`], so that no other setting is lost with it.
    #[serde(deserialize_with = "lenient_list_dates")]
    pub list_dates: ListDates,
    /// The format of [`ListDates::Custom`] ([`crate::date_format`]). One that can't be used
    /// reads as the default.
    #[serde(deserialize_with = "lenient_date_format")]
    pub list_date_format: String,
    /// The same for the first day of the week.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub week_start_chosen: Option<bool>,
    pub work_days: Vec<Weekday>,
    /// Working hours, for the calendar's shading (0–24).
    pub work_start: u8,
    pub work_end: u8,
    /// Opening a message in the reading pane marks it read.
    pub mark_read_on_open: bool,
    /// Which message is selected after the selected one is archived, deleted or moved (#1604).
    pub after_removal: AfterRemoval,
    /// How many seconds a message stays in the reading pane before it is marked read (#1757,
    /// at most [`READ_DELAY_MAX`]); 0 marks it at once. A message opened in a window of its own is
    /// marked at once whatever this says.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub read_delay: u32,
    /// Reminder a new appointment gets, in minutes before it starts.
    pub default_reminder: Option<u32>,
    /// Put the original message under a reply.
    pub quote_on_reply: bool,
    /// Put a reply's or forward's HTML original straight into the body as editable text.
    pub edit_original: bool,
    /// Typing `* `, `- `, `1. ` or `1) ` at the start of a paragraph of an HTML message starts a
    /// list (#973; `compose.type` with `autoList`, which only the keyboard sends).
    pub auto_lists: bool,
    /// Capitalize the first word of a sentence in the message editor.
    pub auto_capitalize: bool,
    /// Lines of body text under each message in the list (0–3).
    pub preview_lines: u8,
    /// The list has group headings (Today, Yesterday…; `view.groups`). Off: one continuous list.
    pub show_groups: bool,
    /// Each row of the list is one line: sender, subject, time and marks (`view.oneLine`).
    #[serde(skip_serializing_if = "is_false")]
    pub one_line: bool,
    /// Most messages one synchronisation downloads per folder (0: all).
    pub sync_limit: u32,
    /// Minutes between automatic Send/Receive runs (0: only when asked).
    pub sync_minutes: u32,
    /// The calendar's time scale: the minutes one row of its hours stands for (60, 30, 15, 10,
    /// 6 or 5; `view.timeScale`).
    pub time_scale: u8,
    /// The date navigator and the Month view say which week of the year a week is
    /// (`view.weekNumbers`).
    pub week_numbers: bool,
    /// A meeting request (or a cancellation) in an Inbox of the owner's own accounts that was
    /// answered from the mail goes to Deleted Items (`calendar.deleteAnsweredRequests`). Off here,
    /// so a session without the window's settings (`mailcraft-cli run`, headless `mcp`) keeps the
    /// request; the window's settings for a new install turn it on, as in Outlook (#755).
    pub delete_answered_requests: bool,
    /// The working hours above are used even when the account's mailbox has its own
    /// (`view.workHours`).
    pub own_work_hours: bool,
    /// The working hours the account's mailbox has, as a host brought them from its server
    /// (`sync.applyMailboxSettings`); they are the ones in effect unless `own_work_hours`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mailbox_hours: Option<crate::cmd::calendar_settings::MailboxHours>,
    /// The folder pane shows the Favorites that are marked here even for an account whose
    /// server has a list of its own (the ones Outlook shows; `view.favorites`). Off unless the
    /// owner turns it on: the server's list is shown where there is one.
    #[serde(skip_serializing_if = "is_false")]
    pub own_favorites: bool,
    /// The time zone the calendar is shown in, by name (`Europe/Berlin`; `view.timeZone`).
    /// Empty: this computer's own, followed when it changes.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub time_zone: String,
    /// A second time zone the calendar's time bar shows beside the first (`view.timeZone`
    /// with `"second"`); empty for none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub second_zone: String,
    /// What the time bar calls the two zones, when the owner gave them names; else the zones'
    /// own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub zone_label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub second_zone_label: String,
    /// The zones the owner chose lately, the latest first: a zone picker lists them after the
    /// computer's own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_zones: Vec<String>,
    /// The rows of the message list stand closer together (`view.density`).
    #[serde(skip_serializing_if = "is_false")]
    pub tight_spacing: bool,
    /// Every other row of the message list wears a faint band, so that where one message ends
    /// and the next begins is seen at a glance (`view.shadeRows`, #1657).
    #[serde(skip_serializing_if = "is_false")]
    pub shade_rows: bool,
    /// An unread message wears a bar in the accent down its row's left edge in place of the dot,
    /// and its subject and time are in the accent's colour too, so that unread mail stands out
    /// down the list (`view.highlightUnread`, #2817). Off unless the owner turns it on, so the list
    /// keeps its dot for everybody else.
    #[serde(skip_serializing_if = "is_false")]
    pub highlight_unread: bool,
    /// A row of the message list has its time at the end of the sender's line, and its subject and
    /// preview run on to the row's end (`view.compactRows`, #2313). Off unless the owner turns it
    /// on: the measured layout is everybody else's.
    #[serde(skip_serializing_if = "is_false")]
    pub compact_rows: bool,
    /// How large the text of the message being read is, in percent (`view.zoom`): read through
    /// [`Prefs::zoom_percent`], which keeps it in range whatever the settings file says.
    pub zoom: u16,
    /// The searches run lately, the latest first (`view.recentSearches`): kept in this computer's
    /// settings and never sent anywhere. Read through [`Prefs::recent_searches`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_searches: Vec<String>,
    /// Work Offline (`sync.offline`): nothing goes to or comes from a server while it is on;
    /// mail that is sent waits in the Outbox. Off unless the owner turns it on; kept between runs.
    #[serde(skip_serializing_if = "is_false")]
    pub offline: bool,
    /// The groups of the message list the owner collapsed, by folder (#929; `view.collapseGroup`,
    /// `view.expandGroup`): each folder opens with them as they were left. A group goes by its
    /// kind and its heading as the list names it in English (`date:Last Month`, `pinned:Pinned`,
    /// `from:` and a sender; [`Prefs::group_key`]), so that the program's own Pinned group, a
    /// date group and a sender's group of the same name are three groups (#2289). Written as
    /// `collapsedGroupKeys`, a field a MailCraft from before kinds doesn't read; a heading that one
    /// kept is `any:` and the heading ([`Prefs::collapsed_before_kinds`]), which stands for every
    /// group of its name. Read through [`Prefs::collapsed_in`], which keeps to the limits whatever
    /// the settings file says.
    #[serde(rename = "collapsedGroupKeys", skip_serializing_if = "BTreeMap::is_empty")]
    pub collapsed_groups: BTreeMap<Id, BTreeSet<String>>,
    /// The groups a MailCraft from before kinds kept collapsed, by their heading alone, as its
    /// settings file has them (`collapsedGroups`, #2289): read and never written.
    /// [`Prefs::cap_collapsed`], which every reading of the settings runs, takes each into
    /// [`Prefs::collapsed_groups`] as `any:` and its heading, whatever the heading looks like: a
    /// sender who was called `date:Today` stays that sender, and is never the Today group.
    #[serde(rename = "collapsedGroups", skip_serializing)]
    pub collapsed_before_kinds: BTreeMap<Id, BTreeSet<String>>,
    /// Arranged by date, mail older than last month is grouped by the months of this year and
    /// then by year, not in one Older group (#929; `view.olderByMonth`).
    #[serde(skip_serializing_if = "is_false")]
    pub older_by_month: bool,
    /// Wait before sending (#950, `send.wait`): the seconds a message sits in the Outbox after
    /// Send, with Undo Send, before it goes. 0 is off, as it is until the owner turns it on; read
    /// through [`Prefs::undo_send`], which keeps it to what the choice offers.
    #[serde(skip_serializing_if = "is_zero_u8")]
    pub undo_send_secs: u8,
}

/// The longest wait File › Options takes before a message in the reading pane is marked read, in
/// seconds ([`Prefs::read_delay`]).
pub const READ_DELAY_MAX: u32 = 999;

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            columns: Default::default(),
            twelve_hour: true,
            week_start: Weekday::Sun,
            clock_chosen: None,
            list_dates: ListDates::Auto,
            list_date_format: crate::date_format::DATE_FORMAT_DEFAULT.into(),
            week_start_chosen: None,
            work_days: vec![Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri],
            work_start: 8,
            work_end: 17,
            mark_read_on_open: true,
            after_removal: AfterRemoval::Heading,
            read_delay: 0,
            default_reminder: Some(15),
            quote_on_reply: true,
            edit_original: false,
            auto_lists: true,
            auto_capitalize: true,
            preview_lines: 1,
            show_groups: true,
            one_line: false,
            sync_limit: 500,
            sync_minutes: 5,
            time_scale: 30,
            week_numbers: false,
            delete_answered_requests: false,
            own_work_hours: false,
            mailbox_hours: None,
            own_favorites: false,
            time_zone: String::new(),
            second_zone: String::new(),
            zone_label: String::new(),
            second_zone_label: String::new(),
            recent_zones: Vec::new(),
            tight_spacing: false,
            shade_rows: false,
            highlight_unread: false,
            compact_rows: false,
            zoom: Prefs::ZOOM_DEFAULT,
            recent_searches: Vec::new(),
            offline: false,
            collapsed_groups: BTreeMap::new(),
            collapsed_before_kinds: BTreeMap::new(),
            older_by_month: false,
            undo_send_secs: 0,
        }
    }
}

impl Prefs {
    /// The waits Undo Send offers, in seconds (0 is off), up to two minutes (#1799). Each fits a
    /// `u8`, so a settings file stays readable by an older version (which reads more than 30 as 30).
    pub const UNDO_SEND_CHOICES: [u8; 8] = [0, 5, 10, 15, 20, 30, 60, 120];
    /// The longest wait offered.
    pub const UNDO_SEND_MOST: u8 = 120;

    /// The seconds to wait before a message goes, 0 for none (a settings file may say anything:
    /// a value the choice doesn't offer is read as the next one up, never more than the most).
    pub fn undo_send(&self) -> u8 {
        let n = self.undo_send_secs.min(Self::UNDO_SEND_MOST);
        Self::UNDO_SEND_CHOICES.iter().copied().filter(|c| *c >= n).min().unwrap_or(Self::UNDO_SEND_MOST)
    }

    /// The zoom of the message being read, in percent: the least, the most, and as it comes.
    pub const ZOOM_MIN: u16 = 50;
    pub const ZOOM_MAX: u16 = 300;
    pub const ZOOM_DEFAULT: u16 = 100;
    /// The most searches the list of recent ones keeps, and the most characters of each.
    pub const RECENT_SEARCHES: usize = 10;
    pub const RECENT_SEARCH_CHARS: usize = 200;
    /// The most folders whose collapsed groups are kept, the most groups of one folder, the most
    /// over all of them, and the most characters of a group's heading (#929).
    ///
    /// The first three multiply in the settings file, so the budget over all folders is what
    /// bounds it: 20,000 headings of 254 characters are about 5 MB, whatever the other two allow.
    /// A folder may keep 2,000, because arranged by sender an ordinary Inbox has more groups than
    /// a few hundred, and Collapse All is to collapse what the owner sees.
    pub const COLLAPSED_FOLDERS: usize = 1_000;
    pub const COLLAPSED_GROUPS: usize = 2_000;
    pub const COLLAPSED_TOTAL: usize = 20_000;
    pub const GROUP_CHARS: usize = 254;

    /// The kinds a collapsed group is kept under (#2289): the program's own Pinned group, a date
    /// group, each arrangement whose headings are words, and `any`, a heading kept by a MailCraft
    /// from before kinds, which stands for every group of its name.
    const GROUP_KINDS: [&'static str; 11] =
        ["pinned", "date", "from", "subject", "size", "importance", "categories", "attachments", "flag", "read", "any"];

    /// The kind of a heading kept by a MailCraft from before kinds (#2289).
    pub const ANY_KIND: &'static str = "any";

    /// How a collapsed group is kept (#2289): its kind ([`SortBy::group_kind`], or `pinned` or
    /// `date`), then its heading.
    pub fn group_key(kind: &str, heading: &str) -> String {
        format!("{kind}:{heading}")
    }

    /// The kind and heading of a group as it is kept, or no kind for a heading kept alone, without
    /// one (which, like `any`, stands for every group of its name, #2289).
    pub fn split_group_key(kept: &str) -> (Option<&str>, &str) {
        match kept.split_once(':') {
            Some((kind, heading)) if Self::GROUP_KINDS.contains(&kind) => (Some(kind), heading),
            _ => (None, kept),
        }
    }

    /// Whether what is kept can be: its heading is at most [`Prefs::GROUP_CHARS`] long.
    fn fits(kept: &str) -> bool {
        Self::split_group_key(kept).1.chars().count() <= Self::GROUP_CHARS
    }

    /// The groups collapsed in `folder` (#929), as many as are kept, each as [`Prefs::group_key`]
    /// writes it (or a heading alone, kept from before kinds).
    pub fn collapsed_in(&self, folder: Id) -> impl Iterator<Item = &str> {
        self.collapsed_groups
            .get(&folder)
            .into_iter()
            .flat_map(|groups| groups.iter())
            .filter(|g| Self::fits(g))
            .take(Self::COLLAPSED_GROUPS)
            .map(String::as_str)
    }

    /// Whether the group kept as `key` ([`Prefs::group_key`]) is collapsed in `folder` (#929):
    /// kept as it is, or its heading kept by a MailCraft from before kinds (#2289), which stands
    /// for every group of that name as it did. Asked of every heading of the list, so it is the set's own
    /// lookup and not a walk: what is kept was cut to the caps when it came in
    /// ([`Prefs::cap_collapsed`]), which is what makes the two the same answer.
    pub fn is_collapsed(&self, folder: Id, key: &str) -> bool {
        if !Self::fits(key) {
            return false;
        }
        let Some(groups) = self.collapsed_groups.get(&folder) else {
            return false;
        };
        groups.contains(key) || Self::kept_before(key).iter().any(|k| groups.contains(k.as_str()))
    }

    /// How the group of `key` can be kept from before kinds (#2289): as `any:` and its heading,
    /// as a settings file of a MailCraft from before kinds is read; and as its heading alone,
    /// where that can't be read as another kind and heading.
    fn kept_before(key: &str) -> Vec<String> {
        let (kind, heading) = Self::split_group_key(key);
        if kind.is_none() || kind == Some(Self::ANY_KIND) {
            return Vec::new();
        }
        let mut kept = vec![Self::group_key(Self::ANY_KIND, heading)];
        if Self::split_group_key(heading).0.is_none() {
            kept.push(heading.to_string());
        }
        kept
    }

    /// Lets the group kept as `key` go in `folder` (#929), and its heading kept alone from before
    /// kinds (#2289), which would otherwise keep it folded. Whether anything was let go.
    pub(crate) fn expand_group(&mut self, folder: Id, key: &str) -> bool {
        let Some(kept) = self.collapsed_groups.get_mut(&folder) else {
            return false;
        };
        let mut was = kept.remove(key);
        for before in Self::kept_before(key) {
            was |= kept.remove(&before);
        }
        if kept.is_empty() {
            self.collapsed_groups.remove(&folder);
        }
        was
    }

    /// How many headings all the folders keep collapsed (#929).
    pub(crate) fn collapsed_count(&self) -> usize {
        self.collapsed_groups.values().map(BTreeSet::len).sum()
    }

    /// Cuts what came from the settings file to what this MailCraft would keep (#929): the
    /// headings too long to be kept, then each folder's to [`Prefs::COLLAPSED_GROUPS`] and all of
    /// them together to [`Prefs::COLLAPSED_TOTAL`], then the folders with nothing left. A file
    /// written by hand, or by a MailCraft whose caps are higher, would otherwise be carried in
    /// memory and written back whole, and [`Prefs::is_collapsed`] would answer from more than the
    /// window can ever show.
    pub fn cap_collapsed(&mut self) {
        // What a MailCraft from before kinds kept, each heading as it was (#2289).
        for (folder, headings) in std::mem::take(&mut self.collapsed_before_kinds) {
            let kept = self.collapsed_groups.entry(folder).or_default();
            kept.extend(headings.iter().map(|heading| Self::group_key(Self::ANY_KIND, heading)));
        }
        // A folder that keeps nothing it can keep takes no place among the folders: left in, a
        // settings file full of empty lists, or of headings too long, would crowd out the folders
        // that keep something (#1318).
        for groups in self.collapsed_groups.values_mut() {
            groups.retain(|g| Self::fits(g));
        }
        self.collapsed_groups.retain(|_, groups| !groups.is_empty());
        let keep: std::collections::HashSet<Id> = self.collapsed_groups.keys().copied().take(Self::COLLAPSED_FOLDERS).collect();
        self.collapsed_groups.retain(|folder, _| keep.contains(folder));
        let mut total = 0usize;
        for groups in self.collapsed_groups.values_mut() {
            let room = Self::COLLAPSED_GROUPS.min(Self::COLLAPSED_TOTAL.saturating_sub(total));
            if groups.len() > room {
                let over: Vec<String> = groups.iter().skip(room).cloned().collect();
                for g in over {
                    groups.remove(&g);
                }
            }
            total += groups.len();
        }
        self.collapsed_groups.retain(|_, groups| !groups.is_empty());
    }

    /// The zoom of the message being read, in percent, in range (a settings file may say anything).
    pub fn zoom_percent(&self) -> u16 {
        self.zoom.clamp(Self::ZOOM_MIN, Self::ZOOM_MAX)
    }

    /// The searches run lately, the latest first: at most [`Prefs::RECENT_SEARCHES`], none empty,
    /// each cut to [`Prefs::RECENT_SEARCH_CHARS`] (a settings file may say anything).
    pub fn recent_searches(&self) -> impl Iterator<Item = &str> {
        self.recent_searches.iter().map(|q| cut_chars(q, Self::RECENT_SEARCH_CHARS)).filter(|q| !q.trim().is_empty()).take(Self::RECENT_SEARCHES)
    }

    /// The clock and the first day of the week that the owner never chose follow the interface
    /// language in the system's region (`own`, `Dated::conventions`: French, or English in
    /// Britain: 24-hour, Monday); the ones they chose are kept. Settings saved before this was
    /// kept count what differs from the old defaults (12-hour, Sunday) as chosen, so they behave
    /// as they always did.
    pub fn follow_conventions(&mut self, own: mailcraft_i18n::date::Conventions) {
        let old = Prefs::default();
        let clock = *self.clock_chosen.get_or_insert(self.twelve_hour != old.twelve_hour);
        let week = *self.week_start_chosen.get_or_insert(self.week_start != old.week_start);
        if !clock {
            self.twelve_hour = own.twelve_hour;
        }
        if !week {
            self.week_start = Weekday::from_index(i64::from(own.week_start));
        }
    }
}

/// The first `max` characters of `text`.
fn cut_chars(text: &str, max: usize) -> &str {
    text.char_indices().nth(max).and_then(|(at, _)| text.get(..at)).unwrap_or(text)
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// How far the word index a search answers from has got (R6.2; [`Session::word_index`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordIndex {
    /// None is kept: the browser, a mailbox kept in no file, or a host that didn't ask for one
    /// ([`Session::index_words`]). A search reads the messages themselves.
    Off,
    /// Its file is being read, or messages are being read into it in the background (`done` of
    /// `total`; both 0 while there is nothing to count yet): what it hasn't got yet is searched
    /// as without an index, more slowly.
    Building { done: usize, total: usize },
    /// It holds every message as it is.
    Complete,
}

/// The events and to-dos an import put in, and the calendar it made for them.
#[derive(Debug, Default, Clone)]
pub(crate) struct ImportedPlans {
    pub events: Vec<Id>,
    pub tasks: Vec<Id>,
    pub notes: Vec<Id>,
    pub journal: Vec<Id>,
    pub calendar: Option<Id>,
}

impl ImportedPlans {
    fn is_empty(&self) -> bool {
        self.events.is_empty() && self.tasks.is_empty() && self.notes.is_empty() && self.journal.is_empty() && self.calendar.is_none()
    }
}

/// The clock commands read; tests and scripts pin it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// A fixed "now" instead of the system clock.
    pub now: Option<Timestamp>,
    /// A fixed zone offset (minutes east of UTC) instead of the system's zone.
    pub offset: Option<i32>,
    /// A zone instead of the system's: this computer as it would be there. (The calendar is
    /// shown in it unless the options name another, [`Prefs::time_zone`].) `offset` goes before
    /// both.
    pub zone: Option<Zone>,
}

#[derive(Clone)]
pub(crate) struct Undo {
    /// Stable identity shared with a host's local sidecar across Undo and Redo.
    token: Arc<()>,
    label: &'static str,
    pub(crate) mailbox: Mailbox,
    /// What the step did to the Microsoft accounts' mail, for keeping them in step when it is
    /// undone ([`crate::undo`]).
    pub(crate) touched: crate::undo::Touched,
    sel: Selection,
    folder: Id,
    /// Whether the step changed mail (a message, a folder), and not only tasks, the calendar or
    /// the like: only then does undoing it select again what it had selected (#485).
    mail: bool,
}

/// The owner's steps of a mailbox another one took the place of while a command runs
/// ([`Session::steps_aside`]), and the groups they had collapsed in it: see the session's fields
/// of these names, and [`Prefs::collapsed_groups`].
pub(crate) struct StepsAside {
    history: Vec<Undo>,
    redo: Vec<Undo>,
    steps_moved: u64,
    undo_send: Option<Id>,
    undo_send_step: Option<u64>,
    collapsed_groups: BTreeMap<Id, BTreeSet<String>>,
}

/// What a mailbox's documents refused to be let go of ([`Session::take_refused_documents`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RefusedDocuments {
    /// The first folders.
    pub named: Vec<RefusedDocument>,
    /// The folders past those.
    pub more: Vec<RefusedDocument>,
}

/// A folder of documents that stays: where it is (the same folder refused again is the same, in
/// whatever language it is said) and what is said of it in the interface language.
#[derive(Debug, PartialEq, Eq)]
pub struct RefusedDocument {
    pub folder: std::path::PathBuf,
    pub said: String,
}

/// What a copy of the whole mailbox is without, counted while it is written
/// ([`Session::message_for_copy`]).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct CopyGaps {
    /// The files that couldn't be read.
    pub files: std::cell::Cell<usize>,
    /// The messages that were still to be sent or uploaded, and never go from the copy.
    pub held: std::cell::Cell<usize>,
}

/// How many texts are read from disk, each time the list is built, to tell two copies of one message.
const MAX_DIGESTS_READ: usize = 200;
/// The longest text that is read for that.
const MAX_DIGEST_BYTES: u64 = 1024 * 1024;

pub struct Session {
    /// Trusted host settings only, never loaded from a mailbox or exposed as command parameters.
    /// Called afresh when a message chooses its account's default signature.
    pub signature_file: Option<Box<dyn Fn(&str) -> Result<Option<mailcraft_model::Signature>, String> + Send + Sync>>,
    pub(crate) signature_file_warning: std::sync::Mutex<Option<String>>,
    pub mailbox: Mailbox,
    pub view: ViewState,
    pub sel: Selection,
    /// Messages whose original (#30) couldn't be read when they were written whole, each once:
    /// looked at again at the next command ([`Session::ask_for_lost_originals`]).
    pub(crate) lost_originals: std::sync::Mutex<Vec<Id>>,
    /// The calendar servers' events whose document wasn't here, or was another version's, when the
    /// owner went to change them (#209 D6): each account and address, and how many more reads ask
    /// for it, until its calendar was read. Never saved.
    pub(crate) dav_wanted: std::sync::Mutex<std::collections::HashMap<(Id, String), u8>>,
    /// The messages said to wait for the bytes they came as (#30), each said once
    /// ([`Session::first_told_held`]).
    told_held: std::sync::Mutex<HashSet<(Id, Held)>>,
    /// The digests of the texts on disk that were compared ([`Session::words_digest`]). In memory only.
    text_digests: std::sync::Mutex<HashMap<ContentRef, [u8; 32]>>,
    /// The list being built had more of them to compare than are read in a go.
    digests_short: std::sync::atomic::AtomicBool,
    /// Those of files in memory ([`Session::file_digest`]).
    file_digests: std::sync::Mutex<Vec<(std::sync::Weak<Vec<u8>>, [u8; 32])>>,
    /// Who the owner sent mail to, as of the revision, opening and message count it was counted
    /// at (`cmd::compose::suggest`, #1803). In memory only.
    pub(crate) send_counts: std::sync::Mutex<Option<((u64, u64, usize), std::sync::Arc<crate::cmd::compose::SendCounts>)>>,
    /// Where each Exchange server account's calendars were read up to, by the version of the
    /// mailbox they were read into (its opening, and the undo or redo that put it in place:
    /// [`Session::openings`], [`Session::restored`]) and the account's address
    /// (`cmd::ews_directory`, #2594): a calendar the server says nothing changed in since isn't
    /// read again. In memory only.
    pub(crate) ews_calendar_states: HashMap<Id, ((u64, u64), String, Vec<mailcraft_model::sync::EwsCalendarState>)>,
    /// The days of each account's calendar its server was asked about, and when (#3465), and how
    /// many times one was. In memory only.
    pub(crate) calendar_days_read: HashMap<Id, crate::cmd::calendar::passed_on::DaysRead>,
    pub(crate) calendar_reads: u64,
    /// Where each Exchange server was when last asked about an account's calendars and contacts
    /// folders (`cmd::ews_directory`, #2594). In memory only.
    pub(crate) ews_places: HashMap<Id, crate::cmd::ews_directory::Places>,
    /// How many requests of an Exchange server's directory were made (`cmd::ews_directory`), and
    /// which of them each account's address books were last taken in from. In memory only.
    pub(crate) ews_turn: std::sync::atomic::AtomicU64,
    pub(crate) ews_books_read: HashMap<Id, crate::cmd::ews_directory::BooksRead>,
    /// What the walks that count the changes waiting to go to each account's server found, chunk by
    /// chunk of the messages (`cmd::graph_up::message_changes`, #2594). In memory only.
    pub(crate) walk_memo: crate::cmd::graph_up::WalkMemo,
    /// The current message being written, if one is open: the one a command acts on when it names
    /// none (#286), shown in the reading pane.
    pub compose: Option<Compose>,
    /// The other messages being written, open at the same time, the one opened or put aside last
    /// at the end ([`crate::composing`]).
    pub composing: Vec<Compose>,
    /// The last id given to a message being written.
    pub(crate) compose_seq: u64,
    /// A signature open in File › Signatures. While there is one, the editing commands
    /// work on it instead of the message being written ([`Session::doc`]).
    pub signature_edit: Option<SignatureEdit>,
    pub prefs: Prefs,
    pub registry: Arc<Registry>,
    /// The keys the commands have ([`Session::key_set`]).
    key_set: crate::keys::KeySet,
    /// The mailbox file, once opened from or saved to one.
    pub path: Option<PathBuf>,
    /// The path above and its one spelling ([`crate::dav_raw::place`]), worked out once for each
    /// path ([`Session::mailbox_place`]).
    place: Option<(PathBuf, PathBuf)>,
    /// The mailbox changed since it was opened or saved.
    pub dirty: bool,
    pub clock: Clock,
    /// Minutes east of UTC at an instant, from a host that knows its owner's zone (a phone), for
    /// when the calendar names no zone and the system names none either ([`Session::offset_at`]).
    /// An explicitly chosen zone and a detected system zone go before it.
    pub fallback_offset: Option<Arc<dyn Fn(Timestamp) -> i32 + Send + Sync>>,
    /// What the last synchronisation reported, for the status bar.
    pub sync_status: String,
    /// The message that Send put in the Outbox with the wait of Undo Send (#950): while it is
    /// there and its time has not come, the window offers Undo ([`Session::undo_send_wait`]).
    /// In memory only.
    pub(crate) undo_send: Option<Id>,
    /// The step count right after that Send: while it is still the count, nothing else has been
    /// done since, and Undo (Ctrl+Z) takes the send back ([`Session::undo_send_latest`]).
    pub(crate) undo_send_step: Option<u64>,
    /// The sync driver's state: what a front end's background jobs remember between looks
    /// ([`crate::sync_driver`]). In memory only, never saved.
    pub driver: crate::sync_driver::Driver,
    /// Send/Receive Progress: the run under way, or the last one, account by account. Kept up
    /// to date by `sync.apply` and `sync.applyGraph`; in memory only, never saved.
    pub sync_progress: crate::cmd::sync_progress::SyncProgress,
    /// Messages kept in step by server id (through Graph, over JMAP): kept between the pages of a run.
    pub(crate) graph_index: crate::cmd::graph_down::ServerIndex,
    /// The Exchange server accounts whose run now under way has had a piece refused, cut or left
    /// out, or a folder blocked: the run's end removes nothing for them (a piece lost earlier in
    /// the run is not made good by one that says all went well). Set by any such piece, cleared
    /// when a run is asked for (`sync.ewsRequest`) and when its last piece has been taken in.
    pub(crate) ews_run_cut: std::collections::HashSet<Id>,
    /// The folders (by server id) each Exchange server account's run now under way has taken a
    /// page of: an online archive's run, only ever in part, sweeps what these said is gone and
    /// nothing else (#1834 review). Cleared as [`Session::ews_run_cut`] is.
    pub(crate) ews_run_read: std::collections::HashMap<Id, std::collections::HashSet<String>>,
    /// The `Message-ID`s each account had before its run now under way brought new mail into its
    /// Inbox or Junk E-mail ([`crate::cmd::account::message_ids`]), as the run first needed them:
    /// kept for the run's later pieces, so that a second copy of one message in a later piece is
    /// as new as the first (#566). Let go of with the run's last piece (an Inbox pass's: its own),
    /// a run that ends without it ([`Session::end_run_unfinished`]), an undo, or another mailbox.
    pub(crate) run_had: std::collections::HashMap<Id, std::collections::HashSet<String>>,
    /// Messages the answer being taken in brought that are new here but no new mail (a folder's
    /// first download, one read afresh): what is snoozed doesn't come back for them
    /// ([`crate::cmd::snooze::after`], #949).
    pub(crate) filled: Vec<Id>,
    /// Messages of Microsoft and JMAP accounts the server wouldn't give whole this session (or, for
    /// JMAP, said it no longer has), by account and server id: the background passes them over
    /// (opening one still asks). Never saved.
    pub(crate) graph_unfetchable: std::collections::HashSet<(Id, String)>,
    /// Messages fetched whole this session although they are outside their account's mail to
    /// keep offline (the owner opened, answered or saved one, #143): kept in full until the
    /// mailbox is opened again, then back to their headers and preview. Never saved.
    pub(crate) kept_for_now: std::collections::HashSet<Id>,
    /// How many times a mailbox took the place of the one before ([`Session::replace_mailbox`]).
    openings: u64,
    /// How many times an undo or redo put another version of the mailbox in place.
    restored: u64,
    /// Messages being moved out of a Microsoft account that were whole in the mailbox file when
    /// it was last saved: only for those is the server's copy removed (R3 spec S19). Never saved.
    pub(crate) saved_whole: std::collections::HashSet<Id>,
    /// What the server refused in the Graph or Exchange run under way, for the status at its end
    /// (S20), by account: another account's run that ends first says none of it. Never saved.
    pub(crate) graph_said: std::collections::HashMap<Id, Vec<String>>,
    /// Lines a JMAP run still has to say, by account. Never saved.
    pub(crate) jmap_said: std::collections::HashMap<Id, Vec<String>>,
    /// How many lines of [`jmap_said`] for that account are a notice rather than a refusal (a
    /// message that went without a delivery receipt). The count a run was refused by leaves them
    /// out, so what is still queued goes at once. Never saved.
    pub(crate) jmap_noted: std::collections::HashMap<Id, usize>,
    /// When each Microsoft account last had every folder read in a Graph run, none passed over
    /// for having the counts it had (#276): the next full sweep is due an hour later. Empty when
    /// a mailbox is opened, so the first run reads everything. Never saved.
    pub(crate) graph_swept: std::collections::HashMap<Id, Timestamp>,
    /// Runs in a row, per Microsoft account, that read in full without finishing every folder while
    /// mail waited set aside (#2401): after a few, that mail no longer forces a full run. Never saved.
    pub(crate) graph_aside_full: std::collections::HashMap<Id, u8>,
    /// Microsoft and JMAP accounts whose last folder listing was cut short (#276): a folder it left
    /// out wasn't read, so the run that follows is no full sweep (and a JMAP run lists again).
    pub(crate) graph_listed_short: std::collections::HashSet<Id>,
    /// The mailboxes of each JMAP account the run under way took in a window of (M6), and whether
    /// that was the whole of the mailbox, once: at its end, only what those whole windows left out is
    /// removed. Never saved.
    pub(crate) jmap_read: std::collections::HashMap<Id, std::collections::HashMap<String, bool>>,
    /// The JMAP accounts a piece of whose run under way had to be cut: that run removes nothing at
    /// its end. Never saved.
    pub(crate) jmap_cut: std::collections::HashSet<Id>,
    /// When each JMAP account's calendars were last read (#1072): a run asks for them again a quarter
    /// of an hour later. Empty when a mailbox is opened, so the first run reads them. Never saved.
    pub(crate) jmap_calendars_read: std::collections::HashMap<Id, Timestamp>,
    /// Set while a command an agent asked for runs (with what the owner allowed it): what the
    /// command did is checked against that ([`crate::agent`]), and undone when it oversteps.
    pub agent: Option<Vec<crate::agent::Class>>,
    /// Whether what runs now is the owner's own doing, where the window knows it: their hand, and not
    /// input the control channel sent, or their yes to what an agent asked. `None`: it is, unless an
    /// agent runs it. What came with a mailbox file goes by this alone. Never saved.
    pub by_owner: Option<bool>,
    /// A script is running commands (the CLI). A compose opened then is marked as started by an
    /// agent or a script, so opening the draft later leaves the original (#1584). Never saved.
    /// Not an agent: the CLI still runs as the owner, without an agent's allow list.
    pub scripted: bool,
    /// The appointments, contacts and tasks the owner is changing in the window and hasn't saved,
    /// set by the window while an agent's command runs: a command that takes one away is undone,
    /// as the owner wasn't asked about it (#494). Never saved.
    pub owner_changing: Vec<Id>,
    /// The messages and folders the owner was shown in a question, set by the window
    /// while the command the owner said yes to runs: a folder emptied on that yes takes none but
    /// these, and what came into it meanwhile stays ([`crate::agent::bind`]). Never saved.
    pub only_shown: Option<crate::agent::bind::Only>,
    /// Who the Save Draft that is running is for (#286): the five-minute timer, a message put
    /// aside unasked, or anybody's asking for it. Never a command's parameter.
    pub(crate) saving: Saving,
    /// A copy of the mailbox the window had the host write off its own thread before switching an
    /// account to Microsoft Graph (the account, where the copy is, and how many
    /// pieces of content it is without): `account.graphSwitch` takes it
    /// instead of writing one itself ([`crate::cmd::graph_switch::prepare_backup`]). Set only by
    /// the window once the copy is on disk, never by a command's params. Never saved.
    pub graph_switch_backup: Option<(Id, PathBuf)>,
    /// Zimbra accounts may be added and kept in step through a Zimbra server's web service: the
    /// switch for testing, off until a tester has confirmed it on a server of their own. Set by the
    /// host (`MAILCRAFT_ZIMBRA=1`), never by a command's params. Never saved.
    pub zimbra: bool,
    /// A folder tree of mbox files read and parsed by the host off the window's thread, waiting
    /// for `file.importFolderTree` with `staged` to put it in (#420). Never saved.
    pub staged_tree: Option<crate::import_tree::Parsed>,
    /// An mbox file read off the window's thread, waiting for `file.import` with `staged` to put it
    /// in (#3366). Never saved.
    #[cfg(not(target_arch = "wasm32"))]
    pub staged_mbox: Option<crate::import_mbox::Read>,
    /// The window's reading of an mbox file, for as long as it goes on ([`Session::importing`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub mbox_reading: std::sync::Weak<crate::import_mbox::Progress>,
    /// The window's reading of a folder of mbox files, for as long as it goes on
    /// ([`Session::importing`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub tree_reading: std::sync::Weak<crate::import_tree::Progress>,
    /// What the host has read of a .pst file off the window's thread, waiting for
    /// `file.importPst` with `staged` to put it in, a batch at a time, and then the report (#815).
    /// Never saved.
    pub staged_pst: Option<crate::import_pst::Staged>,
    /// A .pst import under way, batch by batch: what it has put in, kept as one step to undo when
    /// it ends; Undo waits meanwhile. Never saved.
    pub(crate) pst_running: Option<crate::import_pst::Running>,
    /// The folder named after a file that an import of it made (by the file's identity), in
    /// this session: found again by another run while it is still empty. Never saved.
    pub(crate) pst_tops: HashMap<String, Id>,
    /// More results on the server for the search in view (R6.2): what was asked of the servers
    /// and what they found, never in the mailbox. Never saved.
    pub server_search: crate::cmd::search_server::ServerSearch,
    /// The automatic replies of each account that signs in with Microsoft, as its server last
    /// said (`sync.applyAutomaticReplies`). The server's, read again each session: never saved.
    pub auto_replies: std::collections::HashMap<Id, crate::cmd::auto_replies::Known>,
    pub(crate) history: Vec<Undo>,
    pub(crate) redo: Vec<Undo>,
    /// Counts every change to the steps to undo and redo ([`Session::undo_steps_moved`]).
    steps_moved: u64,
    /// The command under way gave an answer to a meeting that no step may bring another one back beside
    /// ([`crate::cmd::dav_answers::only_answer`]): nothing before it can be undone. Never saved.
    pub(crate) ends_steps: bool,
    /// The steps, and the message Undo Send waits on, of the mailbox the command under way has put
    /// another in place of: they come back with it should the command fail (#3417). Never saved.
    steps_aside: Option<Box<StepsAside>>,
    /// What the last undo or redo couldn't do there (a delete for good, a message sent).
    undo_said: Vec<String>,
    rev: u64,
    /// The calendar selection as [`Session::normalize_calendar_selection`] last left it, and the
    /// revision of the mailbox it was put right against: while neither has changed since, there
    /// is nothing to put right again.
    calendar_settled: Option<(u64, CalendarFocus)>,
    list_cache: Option<ListCache>,
    /// What each folder holds, as of the revision and message count it was counted at
    /// ([`Session::folder_counts`]).
    pub(crate) counts_cache: Option<((u64, usize), Arc<crate::counts::FolderCounts>)>,
    /// The messages the cached counts were last counted over, while they stand for them
    /// ([`Session::folder_counts`], #2594).
    pub(crate) counts_seen: Option<crate::counts::Seen>,
    /// The conversation last asked for ([`Session::conversation`]), as of the revision, message
    /// count and message it was worked out for.
    conversation_cache: Option<((u64, usize, Id, u64, usize), Arc<Vec<Id>>)>,
    /// The conversations of the mailbox ([`Session::threads`]), as of the revision and message
    /// count they were worked out at.
    pub(crate) threads_cache: crate::conversations::ThreadsCache,
    /// The count of changes waiting to go to each account's server, kept while the mailbox stands
    /// as it was ([`crate::unpushed_cache`]).
    pub(crate) unpushed_cache: crate::unpushed_cache::UnpushedCache,
    /// How many times the list was built ([`Session::list_builds`]).
    list_builds: u64,
    /// The message a selection just opened, to be marked read once the command that selected it
    /// has done ([`Session::mark_opened`]): selecting is a reading command, so that a click or
    /// an arrow key doesn't copy the mailbox and compare it afterwards.
    pub(crate) opened: Option<Id>,
    /// The unread message the reading pane shows, waiting for File › Options' seconds to pass
    /// before it is marked read ([`Session::read_waiting`], #1757).
    pub(crate) waiting_read: Option<(Id, u64)>,
    /// How many times a message started waiting in [`Session::waiting_read`]: the second half of
    /// what [`Session::read_waiting`] names, so that the same message selected again starts its
    /// wait again.
    pub(crate) read_waits: u64,
    /// The wait a step's command started (the message a removal went to, #2004), by the second
    /// half of [`Session::waiting_read`], and the step count right after that step: while that
    /// wait and that count stand, the mark made once the seconds are up goes into the step, as
    /// one made at once does ([`Session::read_into_step`]). (An Undo or Redo refused once it ran
    /// puts that step back, and the count it moved on to with it.)
    read_wait_step: Option<(u64, u64)>,
    /// The known correspondents, and the sender warnings worked out against them
    /// ([`Session::sender_warnings`]). Never saved.
    pub(crate) sender_checks: crate::sender_warnings::SenderChecks,
    /// The messages opened whose header block was looked at for lines this version reads by
    /// name ([`Session::lift_working_headers`], #1751): each once a session, and once more after
    /// an Undo or Redo, which may put back a message from before it (as
    /// [`Session::drawn_checked`]). Never saved.
    lifted: std::collections::HashSet<Id>,
    /// The message a selection showed (in the reading pane, or opened), read or not, whose header
    /// lines are looked at once the command that selected it has done ([`Session::opened`] is
    /// the same for one to mark read).
    pub(crate) shown: Option<Id>,
    /// The Digital signatures checked, and the certificates they are checked against
    /// ([`Session::digital_signature`], #30). Never saved.
    pub(crate) signatures: crate::digital_signature::SignatureChecks,
    /// The most bytes a message came as for its Digital signature to be checked on the thread that
    /// asks; a larger one waits for a thread of the front end's ([`Session::digital_signature_waits`]).
    /// No limit in the browser, which has no threads.
    pub signature_at_once: u64,
    /// What the host does so that a draft that is to be Encrypted is kept Encrypted (#30 part 7).
    /// `None` where there is no host that can (the browser, the command line, tests): such a draft
    /// stays on this computer as it was written.
    pub sealer: Option<std::sync::Arc<dyn crate::cmd::encrypting::Sealer>>,
    /// Encrypted messages opened ([`Session::decrypted_message`], #30 part 6): in memory only, never
    /// saved, never in a search, a rule, an undo step or what an agent reads.
    pub(crate) decryptions: crate::decrypt::Decryptions,
    /// Where the content that isn't in memory comes from ([`Session::content`]). `None`: the
    /// content folder beside the mailbox file, where there is one (the desktop); the browser,
    /// which keeps everything in memory, never asks.
    pub content_source: Option<Arc<dyn crate::io::ContentSource>>,
    /// Where the host finds the key of an encrypted mailbox `file.open` is pointed at
    /// (`crate::store::seal`). `None`: such a mailbox opens only if it was unlocked already.
    #[cfg(not(target_arch = "wasm32"))]
    pub mailbox_keys: Option<Arc<dyn crate::store::seal::MailboxKeys>>,
    /// The font files that print the scripts the bundled faces lack (Chinese, Arabic…), best
    /// first, read when something is printed ([`crate::print`], #32). `None`: the system's own
    /// ([`crate::system_fonts::fallback_paths`]), wherever the print is made; empty, the bundled
    /// faces alone.
    pub print_fallbacks: Option<Vec<std::path::PathBuf>>,
    /// Counts the parts brought into memory (caches that read bodies key on it with `rev`).
    loads: u64,
    /// Messages the last search left out because their bodies weren't in memory and loading them
    /// ran past [`Session::search_time`], or because working out what the reading pane shows of
    /// them ran past it or past [`Session::search_work`]; the list says so.
    pub unsearched: usize,
    /// How much of [`Session::search_work`] is left to the search under way, for a body matched as
    /// it is let go of again (`evict`).
    search_work_left: u64,
    /// How much HTML one search may read to work out what bodies show ([`SEARCH_WORK`]).
    pub search_work: u64,
    /// How much HTML the rules may read of mail as it comes in one [`Session::rule_period`]
    /// ([`mailcraft_model::RULE_WORK`]).
    pub rule_work: u64,
    /// How long after a period began [`Session::rule_work`] is given again
    /// ([`mailcraft_model::RULE_PERIOD`]): a period begins as its work is given, and again as the
    /// turn that read its first body ends.
    pub rule_period: std::time::Duration,
    /// What is left of it this period, and when the period began: when its work was given, then
    /// again when the turn that read its first body ended ([`Session::rule_work_left`]).
    pub(crate) rule_left: mailcraft_model::RuleWork,
    rule_given: Option<mailcraft_time::Stopwatch>,
    /// Mail here whole still has rules waiting for a later period ([`Session::rules_tick`]): the
    /// window, and a phone's Send/Receive driver, come back for them.
    pub rules_still_waiting: bool,
    /// Messages whose rules wait for something of them that couldn't be read: not asked for again
    /// until the mailbox is opened again, as a body that couldn't be, or the rules change.
    pub(crate) rules_unread: HashSet<Id>,
    /// The rules those waited by.
    pub(crate) rules_unread_by: Vec<mailcraft_model::Rule>,
    /// The messages here whole whose rules wait, looked for again only in what changed since
    /// ([`crate::rules_due`], #2142).
    pub(crate) due_rules: crate::rules_due::RulesDue,
    /// How long one search spends bringing bodies into memory before it goes with what it has.
    pub search_time: std::time::Duration,
    /// How many bytes brought into messages are kept there ([`LOADED_MAX`]).
    pub loaded_budget: u64,
    /// Messages content was brought into, the longest unused first, with the bytes each took.
    resident: std::collections::VecDeque<(Id, u64)>,
    resident_bytes: u64,
    /// Messages whose showing couldn't bring in what it needs (a picture's or a calendar part's
    /// file missing or damaged): not asked for again every frame, until the mailbox is opened anew.
    display_failed: std::collections::HashSet<Id>,
    /// While a command runs: the messages content was brought into or let go of, each as it was
    /// and as it became ([`Session::put_message`]), so that the state the command started from
    /// (its Undo step, and what a failed command goes back to) has them as they are now. Bringing
    /// content in is not a change to the mailbox.
    swaps: Option<Swaps>,
    /// Since a search that reads bodies brought them in: the query, and whether each message
    /// whose body was let go of since matched it ([`Session::load_bodies_for_search`]). Kept
    /// while the list stays as it was searched (`searched_for`), so that a result opened, whose
    /// body comes in, doesn't search everything again.
    search_pass: Option<(mailcraft_model::search::Query, std::collections::HashMap<Id, bool>)>,
    /// What the list was when `search_pass` was made: its key without the loads and the open
    /// conversations.
    searched_for: Option<String>,
    /// Keep a word index beside the mailbox file, which a search answers from (R6.2): set by a
    /// host that wants it (the desktop app), never by a command's params. Off, a search reads
    /// the messages themselves, as it always does in the browser. Never saved.
    pub index_words: bool,
    /// The language of the window the owner reads this session in, set by the host (the desktop
    /// and the browser follow the owner's choice; the CLI and a headless MCP server leave it
    /// English). What the engine writes for a person is to follow it; commands, their parameters
    /// and what agents read stay English. Never saved in the mailbox file.
    pub interface_language: mailcraft_i18n::Lang,
    /// The region the system's dates are written for (`GB`; `mailcraft_i18n::date::region_of`
    /// the regional format's tag), set by the host with the language: English writes the day
    /// first outside the US (#978). `None`: the language's own way. Never saved.
    pub date_region: Option<String>,
    /// Whether mail can be moved between Gmail's categories (#911): what
    /// [`crate::gmail::GMAIL_CATEGORY_MOVES`] says, and a test may turn it on. Off, the command
    /// is disabled, the window offers nothing, and no move is put in a request for Gmail's API.
    /// Never saved.
    pub gmail_category_moves: bool,
    /// Whether calendar and contacts servers (CalDAV and CardDAV, #209) are read: a preview, on in the desktop app
    /// ([`Session::switch_dav`]) and off everywhere else. Off, their commands are disabled and the
    /// window offers nothing. On, nothing is sent until the owner gives an account a server.
    /// Never saved.
    pub dav_enabled: bool,
    /// Whether this session may send changes to calendar and contacts servers at all (#209 D6, D9):
    /// each account's own word comes on top. Ask [`Session::sends_calendar_changes`] and
    /// [`Session::sends_contact_changes`], not this. Never saved.
    pub dav_writes: bool,
    /// When each account's calendar server was last asked which calendars it has (Unix seconds):
    /// the homes are listed again after an hour ([`crate::cmd::dav_sync`]). Never saved.
    pub dav_listed: std::collections::HashMap<Id, i64>,
    /// When each account's calendar server was last asked for anything (a Unix time that goes up
    /// by at least one at each ask): the one asked longest ago is next, so that every account has its turn.
    /// And how many times, so that each of its calendars has its turn at being read first. Never saved.
    pub dav_asked: std::collections::HashMap<Id, (i64, usize)>,
    /// Resources of a calendar server read in that no event here names, by account and address:
    /// one without an ETag (read again after a day, since nothing else shows that it changed) or
    /// one that gave no event (a to-do, a document that isn't a calendar), so that it is not
    /// fetched again until it changes ([`crate::cmd::dav_sync`]). Never saved: after a restart
    /// each is read once.
    pub dav_seen: std::collections::HashMap<Id, std::collections::HashMap<String, crate::cmd::dav_sync::Seen>>,
    /// The same of each account's contacts server ([`crate::cmd::dav_contacts`]). Never saved.
    pub dav_contacts: crate::cmd::dav_contacts::Memory,
    /// How many times each account's calendar server settings were put away or changed: a read
    /// asked for before (`DavAsk::generation`) is not taken in, even when the settings are the
    /// same again. Never saved, and never cleared: it only goes up.
    pub dav_generation: std::collections::HashMap<Id, u64>,
    /// Each event a calendar server was last asked to make, change or delete, as it was sent (#209
    /// D6): one changed or taken back while the request was out is settled once the answer comes. Never
    /// saved: a request out when the program ends brings no answer.
    pub dav_sent: std::collections::HashMap<Id, mailcraft_model::Event>,
    /// When each account's calendar server was last asked which addresses are the owner's (Unix
    /// seconds). Never saved.
    pub dav_own_asked: std::collections::HashMap<Id, i64>,
    /// The events of [`Session::dav_sent`] that had gone before without an answer (#209 D6): a
    /// server that says they changed there may mean that earlier try. Never saved.
    pub dav_again: std::collections::HashSet<Id>,
    /// For each account, the sync token and change tag each collection was last asked from (#209
    /// D6), until the answer comes. Never saved.
    pub dav_asked_from: std::collections::HashMap<Id, std::collections::HashMap<String, (String, String)>>,
    /// What the command under way put aside of all this, to get back should it fail, and the
    /// documents it is to let go of once it has gone through ([`crate::dav_aside`]). Never saved.
    pub(crate) dav_aside: crate::dav_aside::Aside,
    /// The width and theme each message was last read at in each place (the reading pane, a window
    /// of its own), whether its text part was shown instead of its HTML, and when it was last said
    /// ([`Session::read_at`]): a reply or forward quotes it as it was read where it was asked for,
    /// with what its `@media` hid there left out. A message not read there is quoted with only
    /// what every pane would show of it.
    read_at: HashMap<(Id, ReadIn), (mailcraft_html::Env, bool, u64)>,
    /// The messages whose drawn pictures were looked for ([`Session::note_drawn`]): forgotten
    /// when an Undo or Redo may put back a message from before it, and with another mailbox.
    // lean: one id per message opened; a cap if a session ever opens millions.
    drawn_checked: HashSet<Id>,
    /// How many times [`Session::read_at`] was told something: the age of what it keeps.
    read_count: u64,
    /// The word index of the mailbox file, while [`Session::index_words`] is on and the mailbox
    /// is kept in a file ([`crate::words`]).
    #[cfg(not(target_arch = "wasm32"))]
    words: Option<crate::words::Words>,
    /// A cancelled index whose worker can still be finishing an operation. Wait for it to
    /// finish before opening another, in case the owner switches back to the same file.
    #[cfg(not(target_arch = "wasm32"))]
    words_retiring: Option<crate::words::Words>,
    /// Set by [`Session::let_go_of_words`] so the index stays unloaded while the window is out of
    /// sight: holds the mailbox path, the account ids present when it was parked and the search in
    /// the box then. Cleared on a new search, account removal, path change, or
    /// [`Session::wake_words`].
    #[cfg(not(target_arch = "wasm32"))]
    words_parked: Option<(std::path::PathBuf, Vec<Id>, String)>,
}

/// Message `id` was `old` and is `new`, the same message with more or less of it in memory.
struct Swap {
    id: Id,
    old: Arc<Message>,
    new: Arc<Message>,
}

/// The swaps of a command, one a message where they follow on from each other: a message brought
/// in and let go of again many times (a search that reads every body) keeps only what it was
/// first and what it is last, not every body it held between (#173).
#[derive(Default)]
struct Swaps {
    list: Vec<Swap>,
    /// Where in `list` each message's latest swap is.
    last: std::collections::HashMap<Id, usize>,
}

impl Swaps {
    fn push(&mut self, swap: Swap) {
        if let Some(&i) = self.last.get(&swap.id)
            && let Some(prev) = self.list.get_mut(i)
            && Arc::ptr_eq(&prev.new, &swap.old)
        {
            // `old` became `prev.new` and that became `new`: the same as `old` becoming `new`.
            prev.new = swap.new;
            return;
        }
        self.last.insert(swap.id, self.list.len());
        self.list.push(swap);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.list.len()
    }
}

/// Most places and messages whose reading width and theme are kept ([`Session::read_at`]); the
/// one said longest ago goes first. (One forgotten is quoted with what every pane shows.)
const MAX_READ_AT: usize = 1024;

/// Where a message is read: the main window's reading pane (or a phone's message view), or a
/// window of its own, by the window's number. A reply asked for there quotes it as read there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReadIn {
    #[default]
    Pane,
    Window(u64),
}

/// Why a message that is to be Encrypted isn't put on a server.
const CLEAR_TO_BE_ENCRYPTED: &str = "it is to be Encrypted and isn't yet, so no server is given it";

/// Whether `m`, loaded whole, is to be Encrypted (or is kept on this computer for that) and isn't:
/// what a server would be given of it is its clear text.
pub(crate) fn clear_to_be_encrypted(m: &Message) -> bool {
    (m.encrypt == Some(true) || m.encrypt_with.is_some() || m.local_only) && !crate::cmd::encrypting::kept_encrypted(m)
}

impl Session {
    /// Message `id` was read in `place` at the width and in the theme `env`, its text part shown
    /// instead of its HTML when `as_text` (the host says so each time it shows it, and only when
    /// it had HTML to choose from).
    pub fn read_at(&mut self, id: Id, place: ReadIn, env: mailcraft_html::Env, as_text: bool) {
        self.read_count = self.read_count.saturating_add(1);
        // The pictures its body draws are the body's (looked for once: [`Session::note_drawn`]).
        if !self.drawn_checked.contains(&id)
            && let Some(m) = self.mailbox.messages.get(&id).cloned()
        {
            self.note_drawn(id, &m);
        }
        if self.read_at.len() >= MAX_READ_AT && !self.read_at.contains_key(&(id, place)) {
            // lean: a walk of the 1024 at the cap; an ordered map if it is ever felt.
            if let Some(oldest) = self.read_at.iter().min_by_key(|(_, r)| r.2).map(|(k, _)| *k) {
                self.read_at.remove(&oldest);
            }
        }
        self.read_at.insert((id, place), (env, as_text, self.read_count));
    }

    /// Mark inline the parts of message `id` that its HTML draws, as `seen` (the message with its
    /// body in memory) has it ([`mailcraft_mime_model::drawn_parts`]): for a message read in
    /// before that was told (#1970), so that its signature pictures are no longer attachments,
    /// here or in the list, with its body on disk too. Outside the history: nothing the owner did.
    ///
    /// Looked for once per message with its HTML at hand ([`Session::drawn_checked`]). The
    /// message list and the counts stand through it, as through a read mark: a mark changes
    /// nothing the list is built from, unless it lists by attachments or searches.
    pub fn note_drawn(&mut self, id: Id, seen: &Message) {
        let Some(html) = seen.body.html.as_deref() else { return };
        if self.drawn_checked.contains(&id) {
            return;
        }
        self.drawn_checked.insert(id);
        let Some(m) = self.mailbox.messages.get(&id).filter(|m| !m.draft && m.attachments.iter().any(|a| !a.inline && !a.content_id.is_empty()))
        else {
            return;
        };
        let drawn = mailcraft_mime_model::drawn_parts(html, &m.attachments);
        if drawn.iter().all(|i| m.attachments.get(*i).is_none_or(|a| a.inline)) {
            return;
        }
        let mut copy = Message::clone(m);
        mailcraft_mime_model::mark_parts(&mut copy.attachments, &drawn);
        let stands = self.view.filter == Filter::All
            && mailcraft_model::search::Query::parse(&self.view.search).is_empty()
            // Arranged by Attachments, a picture drawn inline can move its row (#2828).
            && !self.sorts_by(SortBy::Attachments)
            && self.list_cache.as_ref().is_some_and(|c| c.key == self.list_key());
        let counts_before = self.counts_cache.as_ref().map(|(_, counts)| counts.clone());
        let rev_before = self.rev;
        self.put_message(id, copy);
        self.rev += 1;
        self.dirty = true;
        if stands {
            self.keep_through_read_marks(&[], rev_before, counts_before, true);
        }
    }

    /// How message `id` was last read in each place it is remembered in ([`Session::read_as`]).
    pub fn read_elsewhere(&self, id: Id) -> Vec<(mailcraft_html::Env, bool)> {
        let mut out: Vec<_> = self.read_at.iter().filter(|((of, _), _)| *of == id).map(|(_, r)| (r.0, r.1)).collect();
        // In one order, whatever the map's.
        out.sort_by_key(|(env, as_text)| (env.width(), env.dark(), *as_text));
        out
    }

    /// The width and theme message `id` was last read at in `place`, and whether as its text part
    /// ([`Session::read_at`]); `None` when it wasn't read there (or was forgotten).
    pub fn read_as(&self, id: Id, place: ReadIn) -> Option<(mailcraft_html::Env, bool)> {
        self.read_at.get(&(id, place)).map(|r| (r.0, r.1))
    }

    pub fn new(mailbox: Mailbox) -> Self {
        Session::with_clock(mailbox, Clock::default())
    }

    /// A session that reads the time and the zone from `clock`. (The clock is there before the
    /// mailbox is looked at: what zone its times are in is settled by it, [`Session::settle_zone`].)
    pub fn with_clock(mailbox: Mailbox, clock: Clock) -> Self {
        let mut s = Session {
            signature_file: None,
            signature_file_warning: Default::default(),
            mailbox,
            view: ViewState::default(),
            sel: Selection::default(),
            lost_originals: std::sync::Mutex::default(),
            dav_wanted: std::sync::Mutex::default(),
            told_held: std::sync::Mutex::default(),
            text_digests: std::sync::Mutex::default(),
            digests_short: std::sync::atomic::AtomicBool::default(),
            file_digests: std::sync::Mutex::default(),
            send_counts: std::sync::Mutex::default(),
            ews_calendar_states: HashMap::new(),
            calendar_days_read: HashMap::new(),
            calendar_reads: 0,
            ews_places: HashMap::new(),
            ews_turn: std::sync::atomic::AtomicU64::new(0),
            ews_books_read: HashMap::new(),
            walk_memo: Default::default(),
            compose: None,
            composing: Vec::new(),
            compose_seq: 0,
            signature_edit: None,
            prefs: Prefs::default(),
            registry: Arc::new(crate::cmd::registry()),
            key_set: crate::keys::KeySet::OUTLOOK,
            path: None,
            place: None,
            dirty: false,
            clock,
            fallback_offset: None,
            sync_status: String::new(),
            undo_send: None,
            undo_send_step: None,
            driver: Default::default(),
            sync_progress: Default::default(),
            graph_index: Default::default(),
            ews_run_cut: Default::default(),
            ews_run_read: Default::default(),
            run_had: Default::default(),
            filled: Default::default(),
            graph_unfetchable: Default::default(),
            kept_for_now: Default::default(),
            openings: 0,
            restored: 0,
            saved_whole: Default::default(),
            graph_said: std::collections::HashMap::new(),
            jmap_said: std::collections::HashMap::new(),
            jmap_noted: std::collections::HashMap::new(),
            graph_swept: Default::default(),
            graph_aside_full: Default::default(),
            graph_listed_short: Default::default(),
            jmap_read: Default::default(),
            jmap_cut: Default::default(),
            jmap_calendars_read: Default::default(),
            agent: None,
            by_owner: None,
            scripted: false,
            owner_changing: Vec::new(),
            only_shown: None,
            saving: Saving::Asked,
            graph_switch_backup: None,
            zimbra: false,
            staged_tree: None,
            #[cfg(not(target_arch = "wasm32"))]
            staged_mbox: None,
            #[cfg(not(target_arch = "wasm32"))]
            mbox_reading: std::sync::Weak::new(),
            #[cfg(not(target_arch = "wasm32"))]
            tree_reading: std::sync::Weak::new(),
            staged_pst: None,
            pst_running: None,
            pst_tops: HashMap::new(),
            server_search: Default::default(),
            auto_replies: Default::default(),
            history: Vec::new(),
            redo: Vec::new(),
            steps_moved: 0,
            ends_steps: false,
            steps_aside: None,
            undo_said: Vec::new(),
            rev: 0,
            calendar_settled: None,
            list_cache: None,
            counts_cache: None,
            counts_seen: None,
            conversation_cache: None,
            threads_cache: Default::default(),
            unpushed_cache: Default::default(),
            list_builds: 0,
            opened: None,
            waiting_read: None,
            read_waits: 0,
            read_wait_step: None,
            sender_checks: Default::default(),
            lifted: Default::default(),
            shown: None,
            signatures: Default::default(),
            signature_at_once: if cfg!(target_arch = "wasm32") { u64::MAX } else { crate::digital_signature::background::CHECK_AT_ONCE },
            sealer: None,
            decryptions: Default::default(),
            content_source: None,
            #[cfg(not(target_arch = "wasm32"))]
            mailbox_keys: None,
            print_fallbacks: None,
            loads: 0,
            unsearched: 0,
            search_work_left: 0,
            search_work: SEARCH_WORK,
            rule_work: mailcraft_model::RULE_WORK,
            rule_period: mailcraft_model::RULE_PERIOD,
            rule_left: mailcraft_model::RuleWork::default(),
            rule_given: None,
            rules_still_waiting: false,
            rules_unread: HashSet::new(),
            rules_unread_by: Vec::new(),
            due_rules: Default::default(),
            search_time: SEARCH_TIME,
            loaded_budget: LOADED_MAX,
            resident: std::collections::VecDeque::new(),
            resident_bytes: 0,
            display_failed: std::collections::HashSet::new(),
            swaps: None,
            search_pass: None,
            searched_for: None,
            index_words: false,
            interface_language: mailcraft_i18n::Lang::English,
            date_region: None,
            gmail_category_moves: crate::gmail::GMAIL_CATEGORY_MOVES,
            dav_enabled: false,
            dav_writes: false,
            dav_listed: Default::default(),
            dav_asked: Default::default(),
            dav_seen: Default::default(),
            dav_contacts: Default::default(),
            dav_generation: Default::default(),
            dav_sent: Default::default(),
            dav_again: Default::default(),
            dav_own_asked: Default::default(),
            dav_asked_from: Default::default(),
            dav_aside: Default::default(),
            read_at: HashMap::new(),
            drawn_checked: HashSet::new(),
            read_count: 0,
            #[cfg(not(target_arch = "wasm32"))]
            words: None,
            #[cfg(not(target_arch = "wasm32"))]
            words_retiring: None,
            #[cfg(not(target_arch = "wasm32"))]
            words_parked: None,
        };
        s.view.date = s.today();
        s.normalize();
        s.find_opaque_to_read_again();
        s
    }

    /// Calendar servers (#209) as the desktop app has them, from what `MAILCRAFT_DAV` says: `0`
    /// turns them off, `read` has them read only, whatever the accounts say. Not set (or `1`, which
    /// earlier versions wanted for it), each account's own word decides what is sent. (Anything else is
    /// taken for `read`: a misspelt one sends nothing.)
    pub fn switch_dav(&mut self, said: Option<&str>) {
        let said = said.map(str::trim).unwrap_or_default();
        self.dav_enabled = said != "0";
        self.dav_writes = matches!(said, "" | "1");
    }

    /// Whether this session sends changes to calendar and contacts servers at all, for an account
    /// whose owner lets it ([`Session::switch_dav`]).
    pub fn dav_may_send(&self) -> bool {
        self.dav_enabled && self.dav_writes
    }

    /// Whether a change made here in a calendar of the account's calendar server is sent there
    /// (#209 D6): the owner said so for this account. The one place this is decided, with
    /// [`Session::sends_contact_changes`]: whatever lets a server's calendar be changed, or puts a change in
    /// a request, asks here and never `dav_enabled`, which only says that they are read.
    pub fn sends_calendar_changes(&self, account: Id) -> bool {
        self.dav_may_send() && self.mailbox.account(account).and_then(|a| a.dav.as_ref()).is_some_and(|d| d.send_calendars == Some(true))
    }

    /// [`Session::sends_calendar_changes`] for the address books of the account's contacts server (D9).
    pub fn sends_contact_changes(&self, account: Id) -> bool {
        self.dav_may_send() && self.mailbox.account(account).and_then(|a| a.dav.as_ref()).is_some_and(|d| d.send_contacts == Some(true))
    }

    /// A session on an empty mailbox with one local account.
    pub fn empty() -> Self {
        Session::new(Mailbox::with_local_account("", ""))
    }

    /// A session whose clock stands still at `now`, in a zone `offset` minutes east of UTC.
    pub fn at(mailbox: Mailbox, now: Timestamp, offset: i32) -> Self {
        Session::with_clock(mailbox, Clock { now: Some(now), offset: Some(offset), zone: None })
    }

    /// A session whose clock stands still at `now`, with this computer in `zone`.
    pub fn in_zone(mailbox: Mailbox, now: Timestamp, zone: Zone) -> Self {
        Session::with_clock(mailbox, Clock { now: Some(now), offset: None, zone: Some(zone) })
    }

    // ---- time ----

    /// Save the message being written `compose` to Drafts as the five-minute timer does (#286),
    /// as Save Draft saves it but as no step to undo: one that wasn't a draft before is marked
    /// ([`Compose::autosaved`]) so that Don't Save takes it out of Drafts again. For the host's
    /// timer alone, never a command: refused while an agent's command runs.
    pub fn save_in_background(&mut self, compose: u64) -> Result<Value, CmdError> {
        if self.agent.is_some() {
            return Err(CmdError::Failed("a message is saved in the background by the window's own timer alone".into()));
        }
        if self.kept_from_drafts(compose) {
            return Err(CmdError::Failed(
                "a message an agent is writing isn't saved by itself where other people would read it, or on another account's server. Save or discard it".into(),
            ));
        }
        let was = std::mem::replace(&mut self.saving, Saving::Background);
        let r = self.run("compose.saveDraft", &serde_json::json!({"compose": compose}));
        self.saving = was;
        r
    }

    /// Whether the message being written `compose` isn't saved behind the owner's back
    /// ([`Session::save_in_background`]): an agent's that would go up to a shared mailbox's
    /// Drafts, where its members read it, or to another account's server with what it holds of this
    /// one's. It goes there only when the owner saves or sends it.
    pub fn kept_from_drafts(&self, compose: u64) -> bool {
        self.composing_by_id(compose)
            .is_some_and(|c| !c.owner_changed && (crate::agent::shared_drafts(self, c) || crate::agent::carries_elsewhere(self, c)))
    }

    pub fn now(&self) -> Timestamp {
        self.clock.now.unwrap_or_else(mailcraft_time::now)
    }

    /// The zone the calendar is shown in, which is the one the mailbox's wall-clock times are
    /// by: the one the options name ([`Prefs::time_zone`]), else this computer's (followed when
    /// it changes). A clock that is pinned ([`Clock`]) says otherwise.
    pub fn zone(&self) -> Zone {
        if let Some(zone) = self.clock.offset.and_then(|offset| Zone::fixed(offset.clamp(-18 * 60, 18 * 60))) {
            return zone;
        }
        Zone::named(&self.prefs.time_zone).filter(|zone| !zone.is_local()).unwrap_or_else(|| self.system_zone())
    }

    /// This computer's own zone, whatever zone the calendar is shown in.
    pub fn system_zone(&self) -> Zone {
        if let Some(zone) = self.clock.offset.and_then(|offset| Zone::fixed(offset.clamp(-18 * 60, 18 * 60))) {
            return zone;
        }
        self.clock.zone.unwrap_or_else(Zone::system)
    }

    /// The clock the rules run by: now, in the zone the calendar is shown in, with a flag a rule
    /// sets falling due at the end of the working day.
    pub fn rule_clock(&self) -> mailcraft_model::RuleClock {
        mailcraft_model::RuleClock { now: self.now(), zone: self.zone(), due_hour: self.prefs.work_end }
    }

    /// The offset at `ts` of the zone the calendar is shown in, in minutes east of UTC.
    pub fn offset_at(&self, ts: Timestamp) -> i32 {
        self.offsets()(ts)
    }

    /// [`Session::offset_at`] for many instants: the zone is found once (asked of the system and
    /// the settings), not for each (#2594: a list of 100,000 messages asks it for each).
    pub(crate) fn offsets(&self) -> impl Fn(Timestamp) -> i32 + '_ {
        let fixed = self.clock.offset;
        let zone = if fixed.is_none() { self.zone() } else { Zone::LOCAL };
        move |ts| match fixed {
            Some(offset) => offset,
            None => match (&self.fallback_offset, zone.is_local()) {
                (Some(fallback), true) => fallback(ts).clamp(-18 * 60, 18 * 60),
                _ => zone.offset_at(ts),
            },
        }
    }

    /// The offset at `ts`, in minutes east of UTC, that the times of `account`'s mail are shown
    /// by (#1903): its own time zone's, when the owner gave it one; else the zone the calendar is
    /// shown in ([`Session::offset_at`]), as for every account before there were zones of their own.
    pub fn mail_offset_at(&self, account: Id, ts: Timestamp) -> i32 {
        // (Asked for with every row of a list: most mailboxes have no account with a zone of its own.)
        if self.mailbox.accounts.iter().all(|a| a.time_zone.is_empty()) {
            return self.offset_at(ts);
        }
        match self.mailbox.account(account).and_then(mailcraft_model::Account::own_zone) {
            Some(zone) => zone.offset_at(ts),
            None => self.offset_at(ts),
        }
    }

    /// The wall-clock time in the zone the calendar is shown in at `ts`, by the same offset as
    /// [`Session::offset_at`] (the phone's, where the system names no zone).
    pub fn wall_at(&self, ts: Timestamp) -> DateTime {
        DateTime::from_civil_seconds(ts.saturating_add(i64::from(self.offset_at(ts)) * 60))
    }

    /// The instant of a wall-clock time in the zone the calendar is shown in, by the same offset as
    /// [`Session::offset_at`]. Where the offset is the phone's (the system names no zone), a time
    /// the clocks skip or repeat takes the offset in force at the time read as if it were UTC.
    pub fn instant_of(&self, wall: DateTime) -> Timestamp {
        let zone = self.zone();
        match (&self.fallback_offset, zone.is_local(), self.clock.offset) {
            (Some(fallback), true, None) => {
                let first = wall.to_timestamp(0);
                let guess = fallback(first).clamp(-18 * 60, 18 * 60);
                let at = wall.to_timestamp(guess);
                wall.to_timestamp(fallback(at).clamp(-18 * 60, 18 * 60))
            }
            (_, _, Some(offset)) => wall.to_timestamp(offset.clamp(-18 * 60, 18 * 60)),
            _ => zone.instant(wall),
        }
    }

    /// Have the mailbox's wall-clock times be by the clock of the zone the calendar is shown in
    /// ([`Session::zone`]); returns whether anything in the mailbox reads differently for it.
    ///
    /// A mailbox whose times are in that zone already is left alone, which is nearly always. One
    /// that names no zone yet (it was written before zones were kept, or has just got its first
    /// event) is stamped with it, and nothing else changes. One that names another (this
    /// computer was carried to another zone, the owner chose another one in the options, the
    /// file comes from another machine) has its timed events moved to this zone's clock
    /// ([`Mailbox::rebase`](mailcraft_model::Mailbox::rebase)): they stay at their instants,
    /// whole-day events stay on their days, and nothing is noted for a server to be told.
    ///
    /// Called wherever the mailbox or the zone may have changed: when a session is made, before
    /// and after every command, when a mailbox is opened or an undo step brings an older one
    /// back; a front end calls it when it draws, so that the calendar follows the computer's
    /// zone while the program runs.
    pub fn settle_zone(&mut self) -> bool {
        let Some(zone) = self.zone_due() else { return false };
        let stamped = self.mailbox.zone.clone();
        let from = self.mailbox.written_in();
        let moved = self.mailbox.rebase(zone);
        // What was sent to a calendar server and is still to be answered (#209 D6) moves as the
        // events do, so that its answer finds only what really changed here since.
        if let Some(from) = from.filter(|from| *from != zone && !zone.is_local()) {
            for sent in self.dav_sent.values_mut() {
                if let Some((fresh, _)) = sent.rebased(from, zone) {
                    *sent = fresh;
                }
            }
        }
        if self.mailbox.zone == stamped {
            // A name this program doesn't know: the times stay as they are written.
            return false;
        }
        if moved == 0 && (stamped.is_empty() || !self.mailbox.has_times()) {
            // Only the stamp, which rides along with the next save.
            return false;
        }
        log::info!("calendar: the times of {moved} events are now by the clock of {} (they were by {stamped})", self.mailbox.zone);
        // Typed keys and a recurring focus need a fresh selection in the new coordinates;
        // an ordinary event keeps its stable identity and its rebased displayed start.
        self.sel.events.clear();
        self.sel.event = self.sel.event.filter(|id| self.mailbox.event(*id).is_some_and(|event| event.recurrence.is_none()));
        self.sel.event_day = self.sel.event.and_then(|id| self.mailbox.event(id)).map(|event| event.start.date);
        self.rev += 1;
        self.dirty = true;
        true
    }

    /// The zone [`Session::settle_zone`] would move the mailbox's times to, when there is one:
    /// the computer was carried to another zone, or another was chosen in the options, and no
    /// command or frame has settled it since.
    fn zone_due(&self) -> Option<Zone> {
        // (One emptied of its events still names the zone they were by: the next is by today's.)
        if self.mailbox.zone.is_empty() && !self.mailbox.has_times() {
            return None;
        }
        let zone = self.zone();
        (!zone.is_local() && self.mailbox.zone != zone.id()).then_some(zone)
    }

    /// The mailbox as the next command finds it (#1674): [`Session::run`] settles the zone before
    /// anything else, so what is said of an undo or a redo before it runs (an agent's question,
    /// what a window would lose) is worked out of the mailbox it will run on, whether a frame
    /// has settled the zone yet or not. Borrowed when the zone is settled, which is nearly
    /// always; else a copy by the new zone's clock (O(n)).
    pub(crate) fn as_run_finds(&self) -> Cow<'_, Mailbox> {
        match self.zone_due() {
            None => Cow::Borrowed(&self.mailbox),
            Some(zone) => {
                let mut ahead = self.mailbox.clone();
                ahead.rebase(zone);
                Cow::Owned(ahead)
            }
        }
    }

    pub fn local(&self, ts: Timestamp) -> DateTime {
        DateTime::from_timestamp(ts, self.offset_at(ts))
    }

    /// What dates are said in: the interface language, written the way of [`Session::date_region`].
    pub fn dated(&self) -> mailcraft_i18n::date::Dated {
        mailcraft_i18n::date::Dated::new(self.interface_language, self.date_region.as_deref())
    }

    /// `at`'s time as the interface language says it, on the owner's clock.
    pub fn time_said(&self, at: DateTime) -> String {
        mailcraft_i18n::date::time(&self.dated(), at.hour, at.minute, self.prefs.twelve_hour)
    }

    /// `at`'s date (`Sunday, October 11, 2026`) and time as the interface language says them.
    pub fn date_time_said(&self, at: DateTime) -> String {
        let d = at.date;
        let day = mailcraft_i18n::date::Day { year: d.year, month: d.month, day: d.day, weekday: d.weekday().index() };
        format!("{} {}", mailcraft_i18n::date::long(&self.dated(), day), self.time_said(at))
    }

    pub fn local_now(&self) -> DateTime {
        self.local(self.now())
    }

    pub fn today(&self) -> Date {
        self.local_now().date
    }

    /// The keyboard went `way` (`Below` or `Above`) through the message list, to the row the focus
    /// is on now. An agent's moves leave no heading, and take the owner's with them: where the
    /// owner's Delete goes is the owner's, and the focus is no longer where they left it.
    pub(crate) fn went(&mut self, way: AfterRemoval) {
        if self.agent.is_none() {
            self.keep_heading(way);
        } else {
            self.sel.heading = None;
        }
    }

    /// The list's heading is `way`, from the row the focus is on now: after a removal, so that
    /// Delete, Delete goes on the same way.
    pub(crate) fn keep_heading(&mut self, way: AfterRemoval) {
        let sort = self.view.order();
        self.sel.heading = self.sel.focus().map(|id| Heading { way, row: (id, self.sel.focus_copy()), list: self.list_of(), sort });
    }

    /// Which way the keyboard last went through the list, while the focus is still on the row it
    /// came to, in the same list sorted the same way; `None` otherwise.
    pub(crate) fn heading(&self) -> Option<AfterRemoval> {
        let h = self.sel.heading.as_ref()?;
        let here = (self.sel.focus()?, self.sel.focus_copy());
        (h.row == here && h.sort == self.view.order() && h.list == self.list_of()).then_some(h.way)
    }

    /// The list in view ([`ListOf`]), as made on today's date in this zone.
    pub(crate) fn list_of(&self) -> ListOf {
        ListOf::of(&self.view, || format!("{}|{}|{}", self.today().to_days(), self.prefs.week_start.index(), self.zone_key()))
    }

    /// The search in view, made today with the owner's first day of the week (#329): what every
    /// message is matched against (`received:today`, a date without a year).
    pub(crate) fn search_query(&self) -> mailcraft_model::search::Query {
        mailcraft_model::search::Query::parse(&self.view.search).on(self.today(), self.prefs.week_start)
    }

    // ---- state ----

    /// Counts every change to the mailbox (caches key on it).
    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// Changes each time a server's answer about its calendar is taken in, also when that changed
    /// nothing: whether an invitation can be answered may hang on it (`calendar.invitation`).
    pub fn calendar_reads(&self) -> u64 {
        self.calendar_reads
    }

    /// Changes each time another mailbox (or the same file again) is opened: a host that does
    /// something once a mailbox is opened looks for it to change.
    pub fn openings(&self) -> u64 {
        self.openings
    }

    /// Changes each time an undo or redo puts another version of the mailbox in place: what a
    /// front end keeps up to date from the mailbox change by change is worked out afresh.
    pub fn restored(&self) -> u64 {
        self.restored
    }

    /// Where the spelling check stops in the text being edited. The signature block is inside
    /// that text. In a reply or forward, or a draft continuing one, a plain-text quoted original
    /// is not, and neither is text written below it. A new message is checked in full.
    pub fn edit_reach(&self) -> usize {
        crate::cmd::format::spelling_stop(self)
    }

    /// The text being edited and whether it is plain: a signature open in the options, else the
    /// message being written.
    pub fn doc(&self) -> Option<(&RichBody, bool)> {
        match (&self.signature_edit, &self.compose) {
            (Some(e), _) => Some((&e.body, false)),
            (None, Some(c)) => Some((&c.body, c.format == BodyFormat::Plain)),
            (None, None) => None,
        }
    }

    pub fn doc_mut(&mut self) -> Option<Doc<'_>> {
        match (&mut self.signature_edit, &mut self.compose) {
            (Some(e), _) => Some(Doc { body: &mut e.body, dirty: &mut e.dirty, plain: false }),
            (None, Some(c)) => Some(Doc { plain: c.format == BodyFormat::Plain, body: &mut c.body, dirty: &mut c.dirty }),
            (None, None) => None,
        }
    }

    /// The message the reading pane shows.
    pub fn focused_message(&self) -> Option<&Message> {
        self.sel.focus().and_then(|id| self.mailbox.message(id))
    }

    /// The unread message the reading pane shows while File › Options waits a number of seconds
    /// before marking it read (#1757): the host counts them from when this first names it, and
    /// then runs `mail.markShownRead`. With it, a number that changes each time a message starts
    /// waiting, the same one selected again too. None when nothing waits. With no seconds to
    /// wait too, for a message a removal selected while a message is being written (#2004): the
    /// pane may show that one instead.
    pub fn read_waiting(&self) -> Option<(Id, u64)> {
        self.waiting_read
    }

    /// The messages the list in view keeps though they may no longer match the filter or the
    /// search (#428): those selected that were in it when they were selected, while they stay
    /// selected and the list is the one they were selected in. Being in view is still asked of
    /// them (`list::in_view`): one deleted, or moved out of the folder in view, leaves at once.
    pub fn kept(&self) -> Option<Cow<'_, HashSet<Id>>> {
        self.sel.stays.as_ref().and_then(|stays| stays.kept(&self.sel.messages, &self.list_of()))
    }

    /// The selection has just changed: keep those of its messages that `rows` lists (the list in
    /// view as the owner saw it when they selected them) while they stay selected (#428).
    pub fn keep_selected(&mut self, rows: &[Row]) {
        self.sel.stays = Some(Arc::new(Stays::take(&self.sel.messages, rows, &self.list_of())));
    }

    /// The selection has just been made of rows of the list in view: all of it stays in the list
    /// while it is selected (#428).
    pub(crate) fn keep_listed(&mut self) {
        let ids: HashSet<Id> = self.sel.messages.iter().copied().collect();
        self.sel.stays = Some(Arc::new(Stays::of(ids, &self.sel.messages, &self.list_of())));
    }

    /// A click has just changed the selection: keep those of its messages the list in view lists
    /// (#428).
    pub(crate) fn keep_clicked(&mut self) {
        let selection = self.sel.messages.clone();
        let ids = self.in_list(&selection);
        self.sel.stays = Some(Arc::new(Stays::of(ids, &selection, &self.list_of())));
    }

    /// Of `ids`, those the list in view lists (#428, #485), asking of each whether the list shows
    /// it rather than building the list for a click (an agent's clicks, or mail that came while
    /// the list wasn't shown, would have it built each time). What a search finds, only the list
    /// says: the rows built for the mailbox as it is (in the window, those on screen), but for
    /// those kept for a selection let go of since.
    pub(crate) fn in_list(&mut self, ids: &[Id]) -> HashSet<Id> {
        if mailcraft_model::search::Query::parse(&self.view.search).is_empty() {
            let mut shown = crate::list::lists(self, ids);
            // And those of another folder listed under their open conversation (#503).
            if !self.view.open.is_empty() && ids.iter().any(|id| !shown.contains(id)) {
                let rows = self.rows();
                let wanted: HashSet<Id> = ids.iter().copied().collect();
                shown.extend(rows.iter().filter(|r| r.under.is_some() && wanted.contains(&r.id)).map(|r| r.id));
            }
            return shown;
        }
        let wanted: HashSet<Id> = ids.iter().copied().collect();
        let key = self.list_key();
        match &self.list_cache {
            Some(c) if c.key == key => {
                let now = self.kept();
                let gone: HashSet<Id> = c.kept.iter().copied().filter(|id| !now.as_ref().is_some_and(|now| now.contains(id))).collect();
                c.rows.iter().flat_map(|r| r.members.iter()).copied().filter(|id| wanted.contains(id) && !gone.contains(id)).collect()
            }
            _ => self.rows().iter().flat_map(|r| r.members.iter()).copied().filter(|id| wanted.contains(id)).collect(),
        }
    }

    /// What is selected is in the list (#485): when the list in view doesn't show the message
    /// being read, its folder is shown, in the All tab and with no search; when it doesn't show
    /// the rest, the whole of that folder, which has what of it is there; what is in another
    /// folder is let go of. And it stays in the list while it is selected (#428).
    ///
    /// `elsewhere` says the message was asked for from outside the list (an import, Undo, a
    /// new-mail alert): a collapsed group then opens for it, its own row's message included,
    /// because it is the message that was asked for (#929). Picked in the list itself, that row is
    /// the switch that expands the group, so it opens nothing.
    pub(crate) fn show_selected(&mut self, elsewhere: bool) {
        if let Some((id, folder)) = self.focused_message().map(|m| (m.id, m.folder))
            && !self.in_list(&[id]).contains(&id)
        {
            self.view.folder = folder;
            self.show_whole_folder();
        }
        self.select_in_view();
        let selection = self.sel.messages.clone();
        let shown = self.in_list(&selection);
        if !selection.iter().all(|id| shown.contains(id)) {
            if let Some(folder) = self.focused_message().map(|m| m.folder) {
                self.view.folder = folder;
            }
            self.show_whole_folder();
            self.select_in_view();
            self.keep_clicked();
            // On this way out too: a message selected under a collapsed group would otherwise
            // leave the selection again (#929), and this is the way out that a selection the list
            // only partly shows takes.
            self.expand_for_selected(elsewhere);
            return;
        }
        // All of it is listed: what `keep_clicked` would ask again (a Shift+click over thousands
        // of rows asked it of each of them twice).
        self.sel.stays = Some(Arc::new(Stays::of(shown, &selection, &self.list_of())));
        // And in sight: a message selected under a collapsed group would otherwise leave the
        // selection again (#929).
        self.expand_for_selected(elsewhere);
    }

    /// Another list is in view: of what was selected, only what it shows stays selected (#485),
    /// and stays in it while it is selected (#428).
    fn keep_shown(&mut self) {
        if self.sel.messages.is_empty() {
            return;
        }
        let selection = self.sel.messages.clone();
        let shown = self.in_list(&selection);
        if shown.is_empty() {
            self.sel.clear_messages();
            return;
        }
        self.sel.keep_only(&shown);
        self.sel.stays = Some(Arc::new(Stays::of(shown, &self.sel.messages, &self.list_of())));
    }

    /// The list shows the whole folder in view: the All tab, none of Gmail's categories (#911),
    /// and no search.
    pub(crate) fn show_whole_folder(&mut self) {
        self.view.filter = Filter::All;
        self.view.gmail = None;
        self.clear_search();
    }

    /// No search: the list is the folder's again, and what the servers found for the search is
    /// forgotten.
    pub(crate) fn clear_search(&mut self) {
        self.view.search.clear();
        self.server_search.forget();
        self.view.scope = Scope::Folder;
    }

    /// Counts the times content was brought into memory or let go of ([`Session::load_where`]):
    /// not a change to the mailbox, but what is shown of it (a preview, a search) may differ.
    pub fn loads(&self) -> u64 {
        self.loads
    }

    /// The rows of the message list for the folder, filter, search and sort in view. A search
    /// that reads bodies brings the bodies it lacks into memory first, newest first, for as long
    /// as [`Session::search_time`] allows; what it didn't get to is counted in
    /// [`Session::unsearched`].
    pub fn rows(&mut self) -> Arc<Vec<Row>> {
        #[cfg(not(target_arch = "wasm32"))]
        self.retire_previous_words();
        let key = |s: &Session| s.list_key();
        let list = self.list_of();
        Stays::follow(&mut self.sel.stays, &self.sel.messages, &list);
        // The rows stand while what is kept is what they were built for, or while every message
        // they list only because it is selected is still kept: a message comes to be kept only
        // from a list it is in, so one kept since is in these rows already (a command that fails
        // puts back what was kept before it, and these rows go then).
        if let Some((rows, same)) = self.rows_standing() {
            if !same {
                // What they list of a selection made since stays in them too.
                let list = self.list_of();
                Stays::listed(&mut self.sel.stays, &self.sel.messages, &rows, &list);
                if let Some(c) = &mut self.list_cache {
                    c.stays = self.sel.stays.clone();
                }
            }
            return rows;
        }
        let day = self.today();
        let list_now = self.list_state();
        // One time and one amount of reading for the whole search (the browser has no clock to
        // time it by; a deadline past what the clock can say is none), and what it reads of the
        // bodies' shown text kept while it runs (`remembered::pass`).
        let out_of_time = self.search_clock();
        let _pass = mailcraft_model::shown::remembered::pass();
        let mut budget = mailcraft_model::shown::ShownBudget { work: self.search_work, out_of_time: &out_of_time };
        // (Counted once per change to the mailbox: the search finds the messages in view in the
        // folders' own lists, and the list is built from them.)
        let _ = self.folder_counts();
        #[cfg(not(target_arch = "wasm32"))]
        self.words_in_step(!mailcraft_model::search::Query::parse(&self.view.search).is_empty());
        #[cfg(not(target_arch = "wasm32"))]
        let (decided, unverified) = self.search_words(&mut budget);
        #[cfg(target_arch = "wasm32")]
        let (decided, unverified) = (std::collections::HashMap::new(), 0usize);
        let searched = match &self.search_pass {
            // Only content came in or went since this list was searched (a result opened): what
            // was found stands, and nothing is brought in for it again.
            Some((_, hits)) if self.searched_for.as_deref() == Some(list_now.as_str()) => hits.clone(),
            _ => {
                let hits = self.load_bodies_for_search(&decided, &mut budget);
                self.searched_for = self.search_pass.is_some().then_some(list_now);
                hits
            }
        };
        // A list searched across midnight may have matched `received:today` on either day: it is
        // built again on the next call (#329).
        let key = if self.today() == day { key(self) } else { String::new() };
        // (So that the list is built from the folder's own messages: `list::listing`.)
        let _ = self.folder_counts();
        let _ = self.threads();
        self.digests_short.store(false, std::sync::atomic::Ordering::Relaxed);
        let (rows, kept, unfetched, unread) = crate::list::listing(self, &decided, &searched, &mut budget);
        // (What the list spent isn't there for a body let go of later in the same search.)
        self.search_work_left = self.search_work_left.min(budget.work);
        // (A body it didn't bring in is one the list couldn't say of, and counted there.)
        self.unsearched = unverified.saturating_add(unread);
        self.list_builds = self.list_builds.saturating_add(1);
        // What it lists of the selection stays in it too: the rows don't change for that, as each
        // of those matches or is kept already.
        let list = self.list_of();
        Stays::listed(&mut self.sel.stays, &self.sel.messages, &rows, &list);
        let rows = Arc::new(rows);
        let short = self.digests_short.load(std::sync::atomic::Ordering::Relaxed).then(|| self.digests_known());
        self.list_cache = Some(ListCache { key, kept, stays: self.sel.stays.clone(), rows: rows.clone(), unfetched, short });
        rows
    }

    /// What the search of the list in view found of bodies it brought in and let go of again
    /// (`load_bodies_for_search`), while that search is of the list as it is now: for a list built
    /// without bringing anything in (`list::rows`), which can't read them any more.
    pub(crate) fn search_hits(&self) -> std::collections::HashMap<Id, bool> {
        match &self.search_pass {
            Some((_, hits)) if self.searched_for.as_deref() == Some(self.list_state().as_str()) => hits.clone(),
            _ => Default::default(),
        }
    }

    /// What the rules may still read of mail as it comes: what is left of this period's
    /// [`Session::rule_work`], or all of it again once [`Session::rule_period`] has gone by since
    /// the period began ([`Session::rule_work_left`]).
    pub(crate) fn rule_work_now(&mut self) -> mailcraft_model::RuleWork {
        if self.rule_period_over() {
            self.rule_left = mailcraft_model::RuleWork { left: self.rule_work, fresh: true };
            self.rule_given = Some(mailcraft_time::Stopwatch::start());
        }
        // (A budget lowered meanwhile holds at once.)
        self.rule_left.left = self.rule_left.left.min(self.rule_work);
        self.rule_left
    }

    fn rule_period_over(&self) -> bool {
        self.rule_given.is_none_or(|at| at.period_elapsed(self.rule_period))
    }

    /// The rules that wait for mail here whole have their say, within the work of a new period
    /// ([`Session::rule_work`]), with no server answer to take in: the window and the phone call
    /// this at every frame or wake, and it does nothing until [`Session::rule_period`] has gone by
    /// since the last period began (as the turn that read its first body ended, when one did), so
    /// that a body that takes longer than a period to read still leaves the window a period of
    /// frames before the next is read (#2139). Which messages wait is looked for only among those
    /// of the chunks of the map of messages changed since the last look
    /// ([`Session::rules_due_checks`]): none, when nothing changed. Returns the messages a rule
    /// marked for a desktop alert.
    pub fn rules_tick(&mut self) -> Vec<Id> {
        if !self.rule_period_over() {
            return Vec::new();
        }
        let said = crate::cmd::with_rule_work(self, |_| Ok(serde_json::json!({})));
        said.ok().map(|v| crate::arrivals::alerts_in(&v)).unwrap_or_default()
    }

    /// What a turn of the rules left of the work [`Session::rule_work_now`] gave it. A turn that
    /// read the first body of its period (read whatever it costs) begins the period again as it
    /// ends: the next period's work is given a whole [`Session::rule_period`] after that turn,
    /// however long the read took (#2139). A turn that read nothing, or read only within what was
    /// left of a period already under way, leaves the period as it was, so answers that keep
    /// coming don't hold the next one off.
    pub(crate) fn rule_work_left(&mut self, left: mailcraft_model::RuleWork) {
        if self.rule_left.fresh && !left.fresh {
            self.rule_given = Some(mailcraft_time::Stopwatch::start());
        }
        self.rule_left = left;
    }

    /// The rows last built ([`Session::rows`]) while they stand: of the list in view, as it is now
    /// (the content brought in too), and what they list only because it was selected still kept;
    /// with whether the selection's stays are the ones they were built for. A list that was short of
    /// texts to compare stands until more of them are known.
    fn rows_standing(&self) -> Option<(Arc<Vec<Row>>, bool)> {
        let c = self.list_cache.as_ref().filter(|c| c.key == self.list_key() && c.short.is_none_or(|then| then == self.digests_known()))?;
        let same = match (&c.stays, &self.sel.stays) {
            (Some(then), Some(now)) => Arc::ptr_eq(then, now),
            (then, now) => then.is_none() && now.is_none(),
        };
        let still = || {
            let now = self.kept();
            c.kept.iter().all(|id| now.as_ref().is_some_and(|now| now.contains(id)))
        };
        (same || still()).then(|| (c.rows.clone(), same))
    }

    /// Whether a search begun now has run past [`Session::search_time`] (never, in the browser,
    /// which has no clock to time it by; nor when the deadline is past what the clock can say).
    pub(crate) fn search_clock(&self) -> impl Fn() -> bool + use<> {
        #[cfg(not(target_arch = "wasm32"))]
        let deadline = std::time::Instant::now().checked_add(self.search_time);
        #[cfg(not(target_arch = "wasm32"))]
        let out = move || deadline.is_some_and(|d| std::time::Instant::now() >= d);
        #[cfg(target_arch = "wasm32")]
        let out = || false;
        out
    }

    /// How many of the messages the list in view looks at are not fetched whole (a Microsoft
    /// account's message of which only the headers and a preview are here, R3.2): a search of
    /// them reads only their beginning, and the window says so. Counted when the list is built
    /// ([`Session::rows`]), which the window does before asking.
    pub fn unfetched_in_view(&self) -> usize {
        self.list_cache.as_ref().map_or(0, |c| c.unfetched)
    }

    /// What tells the texts of two copies of one message apart while they are on disk
    /// ([`mailcraft_model::second_copies`]): the SHA-256 of their words, each read once. Of at most
    /// [`MAX_DIGESTS_READ`] in a go, each of at most [`MAX_DIGEST_BYTES`]: a pair past that is shown
    /// as two until the list is built again. And that of a file in memory, as content kept outside is
    /// named by.
    pub(crate) fn words_digest(&self) -> impl Fn(mailcraft_model::CopyPart<'_>) -> Option<[u8; 32]> + '_ {
        let sha256 = crate::cmd::gone_folders::sha256;
        let of = move |text: &str| sha256(&mailcraft_model::bare_words(text).collect::<Vec<u8>>());
        let left = std::cell::Cell::new(MAX_DIGESTS_READ);
        move |words| {
            let r = match words {
                mailcraft_model::CopyPart::Text(text) => return of(text),
                mailcraft_model::CopyPart::File(bytes) => return self.file_digest(bytes),
                mailcraft_model::CopyPart::KeptText(r) => r,
            };
            if let Some(known) = self.text_digests.lock().ok().and_then(|known| known.get(&r).copied()) {
                return Some(known);
            }
            if r.len > MAX_DIGEST_BYTES {
                return None;
            }
            let Some(fewer) = left.get().checked_sub(1) else {
                self.digests_short.store(true, std::sync::atomic::Ordering::Relaxed);
                return None;
            };
            left.set(fewer);
            let bytes = self.fetch(&r).ok()?;
            let digest = of(std::str::from_utf8(&bytes).ok()?)?;
            if let Ok(mut known) = self.text_digests.lock() {
                // lean: emptied when full; 100,000 texts are some 8 MB.
                if known.len() >= 100_000 {
                    known.clear();
                }
                known.insert(r, digest);
            }
            Some(digest)
        }
    }

    /// How many digests of texts on disk there are ([`Session::words_digest`]).
    fn digests_known(&self) -> usize {
        self.text_digests.lock().map_or(0, |known| known.len())
    }

    /// The SHA-256 of a file in memory, worked out once while it is there: the list may be built
    /// often with a large one open.
    fn file_digest(&self, bytes: &Arc<Vec<u8>>) -> Option<[u8; 32]> {
        // (A weak reference keeps the address from being another file's.)
        let same = |(file, _): &&(std::sync::Weak<Vec<u8>>, [u8; 32])| std::ptr::eq(file.as_ptr(), Arc::as_ptr(bytes));
        if let Some(known) = self.file_digests.lock().ok().and_then(|known| known.iter().find(same).map(|(_, digest)| *digest)) {
            return Some(known);
        }
        let digest = crate::cmd::gone_folders::sha256(bytes)?;
        if let Ok(mut known) = self.file_digests.lock() {
            known.retain(|(file, _)| file.strong_count() > 0);
            known.truncate(100);
            known.insert(0, (Arc::downgrade(bytes), digest));
        }
        Some(digest)
    }

    /// The messages of the conversation `id` is part of ([`Mailbox::conversation`]: same
    /// account, same topic, one thread, oldest first), kept while the mailbox doesn't change:
    /// the reading pane asks at every frame.
    pub fn conversation(&mut self, id: Id) -> Arc<Vec<Id>> {
        // (Texts brought into memory can be compared, which too long ones on disk aren't; and so can
        // those the list read since.)
        let mut key = (self.rev, self.mailbox.messages.len(), id, self.loads, self.digests_known());
        if let Some((at, thread)) = &self.conversation_cache
            && *at == key
        {
            return thread.clone();
        }
        let threads = self.threads();
        let thread = self.mailbox.conversation_in(&threads, id, &self.words_digest());
        key.4 = self.digests_known();
        // A list built when no more were to be read counts as this does once they were, here or by
        // `mail.get`. (Its rows stand until then, as they do when texts were brought in:
        // [`Session::rows_in_view`].)
        if let Some(list) = self.list_cache.as_mut().filter(|list| list.short.is_some_and(|then| then != key.4)) {
            list.short = None;
            list.key.insert(0, '*');
        }
        let thread = Arc::new(thread);
        self.conversation_cache = Some((key, thread.clone()));
        thread
    }

    /// How many times the message list was built ([`Session::rows`]): for tests and diagnostics.
    pub fn list_builds(&self) -> u64 {
        self.list_builds
    }

    /// Whether the list's order reads `by`: it is the first key or one of the further ones.
    fn sorts_by(&self, by: SortBy) -> bool {
        self.view.sort == by || self.view.then_by.iter().any(|k| k.by == by)
    }

    /// How many messages were looked at for rules that wait ([`Session::rules_tick`], and each
    /// server answer taken in): those of a chunk of the map of messages changed since the last
    /// look, and no others ([`crate::rules_due`]). For tests and diagnostics.
    pub fn rules_due_checks(&self) -> u64 {
        self.due_rules.checked()
    }

    /// The earliest Return time later than `after` that a snoozed message waits for (#949), if one
    /// does: for the window to wake by. Cheap at every frame, as the rules' turn is.
    pub fn next_return(&mut self, after: Timestamp) -> Option<Timestamp> {
        self.due_rules.update(&self.mailbox.messages);
        self.due_rules.next_return(after)
    }

    /// After a command changed the mailbox, before the revision moves on: when nothing the list
    /// is built from changed with the messages it changed (at most `MOST` of them; the same
    /// messages, in the same folders, with the same dates, subjects, senders, pins, importance,
    /// categories, sizes and conversations: a flag, a read mark, a category's colour), and the list in view is
    /// unfiltered, unsearched and built, those of them whose read state changed. The list
    /// then stands, with its rows' unread counts put right, rather than being built again
    /// ([`Session::keep_through_read_marks`]), as a click that opens an unread message, a flag,
    /// or a read mark coming down from the server would otherwise cost a frame of the list over
    /// a large folder. `None` when anything else changed, or nothing did, or a read mark or flag
    /// moves rows of a list arranged by Read or Flag (#2828).
    fn list_stands(&self, before: &Mailbox, changes: &[(Id, Option<Arc<Message>>, Option<Arc<Message>>)]) -> Option<Vec<Id>> {
        const MOST: usize = 1024;
        if self.view.filter != Filter::All || !mailcraft_model::search::Query::parse(&self.view.search).is_empty() {
            return None;
        }
        if changes.is_empty() || changes.len() > MOST || !self.list_cache.as_ref().is_some_and(|c| c.key == self.list_key()) {
            return None;
        }
        // What the list reads of the rest of the mailbox: which folders there are, where and of
        // what kind (a conversation leaves out Deleted Items and what is under it), the accounts'
        // addresses, the categories. Not what a synchronisation notes in a folder or an account
        // at each run (how far it has read, the server's ids), which would build the list again
        // every time mail is looked for.
        let folders = |mb: &Mailbox| mb.folders.iter().map(|f| (f.id, f.account, f.parent, f.kind)).collect::<Vec<_>>();
        let accounts = |mb: &Mailbox| mb.accounts.iter().map(|a| (a.id, a.kind, a.email.clone(), a.hide_gmail_categories)).collect::<Vec<_>>();
        if folders(before) != folders(&self.mailbox) || accounts(before) != accounts(&self.mailbox) || before.categories != self.mailbox.categories {
            return None;
        }
        let same = |a: &Message, b: &Message| {
            (a.folder, a.account, a.received, a.date, a.pinned, a.importance, a.unfetched, a.gmail_category)
                == (b.folder, b.account, b.received, b.date, b.pinned, b.importance, b.unfetched, b.gmail_category)
                && a.subject == b.subject
                && a.from == b.from
                && a.categories == b.categories
                && a.list_size() == b.list_size()
                // (What groups it into its conversation, #795: a header or a conversation id the
                // server gave regroups the rows of conversation view.)
                && crate::conversations::same_grouping(a, b)
        };
        let mut read = Vec::new();
        for (id, was, now) in changes {
            let (Some(was), Some(now)) = (was, now) else { return None };
            // The rows' order reads Read and Flag when the list is arranged by them (#2828).
            if !same(was, now)
                || (was.flag != now.flag && self.sorts_by(SortBy::Flag))
                || (self.sorts_by(SortBy::Attachments) && crate::columns::sorts_with_files(was) != crate::columns::sorts_with_files(now))
            {
                return None;
            }
            // On top of a list by date while it has come back and isn't read (#949).
            if self.view.sort == SortBy::Date && was.came_back() != now.came_back() {
                return None;
            }
            if was.read != now.read {
                if self.sorts_by(SortBy::Read) {
                    return None;
                }
                read.push(*id);
            }
        }
        Some(read)
    }

    /// After a command changed the messages in `changes` (each as it was and is now), under the
    /// revision after `before`'s: the counts as they stood before it (`stood`, those of the
    /// cache then; `aside`, those a command that is a step of the history put aside) are brought
    /// in step with the change rather than counted again over every message. Counts the command
    /// counted as it ran, or already in step (read marks alone), are left as they are. Only
    /// counts of the mailbox as the command found it (`before`: its revision and its number of
    /// messages, the key of [`Session::folder_counts`]) are carried: a mailbox changed outside a
    /// command under the same revision (mail that came) is counted again.
    fn counts_through(
        &mut self,
        changes: &[(Id, Option<Arc<Message>>, Option<Arc<Message>>)],
        before: (u64, usize),
        stood: Option<*const crate::counts::FolderCounts>,
        aside: Option<((u64, usize), Arc<crate::counts::FolderCounts>)>,
    ) {
        let now = (self.rev, self.mailbox.messages.len());
        let base = match self.counts_cache.take() {
            None => aside.filter(|(at, _)| *at == before),
            Some(cached) if cached.0 == before && stood.is_some_and(|p| std::ptr::eq(p, Arc::as_ptr(&cached.1))) => Some(cached),
            Some(cached) => {
                self.counts_cache = Some(cached);
                None
            }
        };
        if let Some((_, mut counts)) = base
            && Arc::make_mut(&mut counts).apply(changes)
        {
            self.counts_cache = Some((now, counts));
        }
    }

    /// The message a selection opened ([`Session::opened`]) is marked read, once the command
    /// that selected it has done. After a command on the light path (`light`), whose copy of the
    /// mailbox wasn't taken, this is the one change: the list, the counts and the conversation
    /// are carried through it as through any read mark alone ([`Session::list_stands`]).
    /// Otherwise the command's own comparison sees it.
    fn mark_opened_read(&mut self, id: Id, light: bool, counts_before: Option<Arc<crate::counts::FolderCounts>>) {
        let Some(old) = self.mailbox.messages.get(&id).cloned().filter(|m| !m.read && !m.draft) else { return };
        let carried = light
            && self.view.filter == Filter::All
            && mailcraft_model::search::Query::parse(&self.view.search).is_empty()
            // Arranged by Read, the opened message belongs elsewhere in the rows now (#2828).
            && !self.sorts_by(SortBy::Read)
            // So does snoozed mail that came back, on top of a date-sorted list until read (#949).
            && !(self.view.sort == SortBy::Date && old.came_back())
            && self.list_cache.as_ref().is_some_and(|c| c.key == self.list_key());
        let Ok(m) = self.mailbox.message_mut(id) else { return };
        m.read = true;
        self.dirty = true;
        if !light {
            // A new revision whatever the command's own comparison does after (an Undo or Redo
            // that moved it on already doesn't again): a save of the one before never counts
            // the mark as saved.
            self.rev += 1;
            return;
        }
        self.hold([&old]);
        let rev_before = self.rev;
        self.rev += 1;
        if carried {
            self.keep_through_read_marks(&[id], rev_before, counts_before, true);
        }
        self.keep_thread_index(rev_before);
    }

    /// Message `id`, waiting since `wait` ([`Session::waiting_read`]), is to be marked read now
    /// that File › Options' seconds are up (`mail.markShownRead`). When a step's command started
    /// that wait (the message a removal went to, #2004), and that step is still the last one
    /// done (nothing done or undone since, as for [`Session::undo_send_latest`]), the step holds
    /// the message read, as [`Session::run`] has it hold a mark made at once: its Undo leaves
    /// the message read, one the step moved too included.
    pub(crate) fn read_into_step(&mut self, id: Id, wait: u64) {
        if self.read_wait_step != Some((wait, self.steps_moved)) {
            return;
        }
        let Some(was) = self.history.last().and_then(|step| step.mailbox.messages.get(&id)).filter(|m| !m.read) else { return };
        let mut read = Message::clone(was);
        read.read = true;
        let read = Arc::new(read);
        // What it keeps on disk (its header block, from before its lines were lifted) may be named
        // by the copy it replaces alone: kept from the sweep before that copy is let go of, as
        // [`Session::revise_step_messages`] keeps what it puts in a step.
        self.hold([&read]);
        let Some(step) = self.history.last_mut() else { return };
        step.mailbox.messages.insert(id, read);
        // And read as the step left it, where that is noted (the message of a Microsoft, Exchange
        // or JMAP account): the mark is then no change of the step's, as one made at once isn't.
        if let Some(after) = step.touched.message_mut(id) {
            Arc::make_mut(after).read = true;
        }
    }

    /// Message `id`, just opened: the header lines this version reads by name that an earlier
    /// version left in its block are put back on it (#1751), so that mail read before an update
    /// is read as mail that came after it (Unsubscribe, the sender checks). Its block is brought
    /// in for that, once a session; the message changes only when a line comes back. On the
    /// light path (`light`) the message as it was is held, as [`Session::mark_opened_read`]
    /// holds it.
    fn lift_working_headers(&mut self, id: Id, light: bool) {
        if !self.lifted.insert(id) {
            return;
        }
        let Some(old) = self.mailbox.messages.get(&id).cloned().filter(|m| !m.header_block.is_empty()) else { return };
        let mut lifted = Message::clone(&self.with_header_block(old.clone()));
        if !lifted.header_block.is_loaded() {
            // The block couldn't be read: tried again the next time it is shown.
            self.lifted.remove(&id);
            return;
        }
        if !lifted.lift_working() {
            return;
        }
        // A newly available header can affect a search or the displayed size of an older
        // message. Folder counts and conversation grouping never read these headers.
        let list_stands = light
            && self.view.filter == Filter::All
            && mailcraft_model::search::Query::parse(&self.view.search).is_empty()
            && self.list_cache.as_ref().is_some_and(|cache| cache.key == self.list_key())
            && old.list_size() == lifted.list_size();
        let Ok(m) = self.mailbox.message_mut(id) else { return };
        (m.headers, m.header_block) = (lifted.headers, lifted.header_block);
        self.dirty = true;
        let rev_before = self.rev;
        self.rev += 1;
        if light {
            self.hold([&old]);
            let counts_before = self.counts_cache.as_ref().map(|(_, counts)| counts.clone());
            self.keep_through_read_marks(&[], rev_before, counts_before, list_stands);
            self.keep_thread_index(rev_before);
        }
    }

    /// The list, the counts and the conversation stand through the read marks of `changed`
    /// ([`Session::list_stands`]), with the rows' and the folders' unread counts put right,
    /// under the revision after them. The list is carried only if `keep_list` is set.
    /// Only caches from `rev_before` are carried over. Counts or a
    /// conversation left from an earlier revision, which a command that is no step of the
    /// history changed the mailbox past, stay behind it and are worked out afresh when asked.
    /// And of the counts, only those that stood before the command ran (`counts_before`): counts
    /// the command built as it ran, under the same revision but over the mailbox after the marks
    /// (Undo and Redo show what they select again, which builds the list, and so the counts, for
    /// a message listed under its open conversation), already have them, and would have them
    /// twice; they are let go of, to be counted again when asked.
    fn keep_through_read_marks(&mut self, read: &[Id], rev_before: u64, counts_before: Option<Arc<crate::counts::FolderCounts>>, keep_list: bool) {
        let key = keep_list.then(|| self.list_key());
        let rev = self.rev;
        let mb = &self.mailbox;
        if let Some(key) = key
            && let Some(cache) = &mut self.list_cache
        {
            let marked: HashSet<Id> = read.iter().copied().collect();
            // The rows found first: the rows are this list's own to change only when one is
            // to be (a copy of all of them, while the window holds them too).
            let at: Vec<usize> = if marked.is_empty() {
                Vec::new()
            } else {
                cache.rows.iter().enumerate().filter(|(_, r)| r.members.iter().any(|m| marked.contains(m))).map(|(i, _)| i).collect()
            };
            if !at.is_empty() {
                let rows = Arc::make_mut(&mut cache.rows);
                for i in at {
                    if let Some(row) = rows.get_mut(i) {
                        row.unread = row.members.iter().filter(|m| mb.message(**m).is_some_and(|m| !m.read)).count();
                    }
                }
            }
            cache.key = key;
        }
        // (The clone of the `Arc` is let go of before the counts are changed in place, so that
        // changing them doesn't copy them.)
        let stood = self.counts_cache.as_ref().is_some_and(|(_, counts)| counts_before.as_ref().is_some_and(|b| Arc::ptr_eq(b, counts)));
        drop(counts_before);
        // (A read mark adds or takes away no message: counts of another number of messages are of
        // a mailbox changed outside a command, and are counted again.)
        if stood
            && let Some((at, counts)) = &mut self.counts_cache
            && *at == (rev_before, mb.messages.len())
        {
            if !read.is_empty() {
                let counts = Arc::make_mut(counts);
                for m in read.iter().filter_map(|id| mb.message(*id)) {
                    counts.read_changed(m.folder, m.account, m.gmail_category, m.read);
                }
            }
            *at = (rev, mb.messages.len());
        }
        if let Some((at, _)) = &mut self.conversation_cache
            && at.0 == rev_before
        {
            at.0 = rev;
        }
    }

    /// The rows of the message list as it was last built, while they are of the list in view: what
    /// the window shows, which a search's passes over bodies kept on disk may have added to, and
    /// still shows when content was brought into memory since (the reading pane, drawn after the
    /// list). For a caller that can't build them ([`Session::rows`]); `None` when they are of
    /// another list.
    pub fn rows_in_view(&self) -> Option<Arc<Vec<Row>>> {
        let shown = self.shown_key();
        self.list_cache.as_ref().filter(|c| c.key.split_once('|').is_some_and(|(_, key)| key == shown)).map(|c| c.rows.clone())
    }

    /// What the message list is built from, but for the content brought into memory or let go of.
    fn list_state(&self) -> String {
        use std::hash::{Hash, Hasher};
        // The groups collapsed in the folder in view (#929), by a hash as for the open
        // conversations ([`Session::shown_key`]): their headings can come to hundreds of KB, and
        // the key is built several times a frame (#2432).
        let mut collapsed = std::hash::DefaultHasher::new();
        let mut folded = 0usize;
        for group in self.prefs.collapsed_in(self.view.folder) {
            group.hash(&mut collapsed);
            folded = folded.saturating_add(1);
        }
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}:{:x}|{:?}|{}",
            self.rev,
            self.today().to_days(),
            // `received:"last week"` is other days for another first day of the week, and
            // `received:today` other messages in another zone on the same date (#329).
            self.prefs.week_start.index(),
            self.zone_key(),
            self.words_finished(),
            self.prefs.show_groups,
            self.prefs.older_by_month,
            folded,
            collapsed.finish(),
            // (Not saved with the rest of the view, so not in its text.)
            self.view.gmail,
            serde_json::to_string(&self.view).unwrap_or_default()
        )
    }

    /// The zone dates are searched in, for the keys searches are kept under (#329): its name, or
    /// for this computer's zone when the system names none, its offset now.
    pub fn zone_key(&self) -> String {
        let zone = self.zone();
        if zone.is_local() { format!("{:+}", self.offset_at(self.now())) } else { zone.id() }
    }

    /// The key the message list is kept under ([`Session::rows`]).
    fn list_key(&self) -> String {
        format!("{}|{}", self.loads, self.shown_key())
    }

    /// [`Session::list_key`] but for the content brought into memory or let go of. Which
    /// conversations are open (#503) isn't in the view's settings, and opening one in a search's
    /// list lists what was found again, without searching again. They are in it by a hash: up to
    /// 1,000 subjects, on every call.
    fn shown_key(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut open = std::hash::DefaultHasher::new();
        self.view.open.hash(&mut open);
        format!("{}|{}:{:x}", self.list_state(), self.view.open.len(), open.finish())
    }

    /// Cancel an index for a mailbox that is no longer open. Its worker may still be in
    /// a disk operation, so leave the join for a later tick and search without the index.
    #[cfg(not(target_arch = "wasm32"))]
    fn retire_previous_words(&mut self) -> bool {
        if self.words.as_ref().is_some_and(|words| !self.index_words || self.path.as_deref() != Some(words.mailbox()))
            && let Some(words) = self.words.take()
        {
            words.cancel();
            self.words_retiring = Some(words);
            self.list_cache = None;
        }
        if self.words_retiring.as_ref().is_some_and(crate::words::Words::worker_running) {
            return false;
        }
        if self.words_retiring.take().is_some() {
            self.list_cache = None;
        }
        true
    }

    /// The old mailbox whose index worker has not exited yet. The desktop keeps its lock
    /// until this returns no path, so another process cannot write the same index.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn retiring_word_index_mailbox(&mut self) -> Option<&std::path::Path> {
        self.retire_previous_words();
        self.words_retiring.as_ref().map(crate::words::Words::worker_mailbox)
    }

    /// Keep the word index of the mailbox file ([`crate::words`]) while [`Session::index_words`]
    /// is on and the mailbox is kept in a file: the one beside the file it is kept in now (read,
    /// and built where it lacks messages, in the background), brought in step with the mailbox
    /// before a search is answered (`search`), when an account went, and when the background is
    /// done.
    #[cfg(not(target_arch = "wasm32"))]
    fn words_in_step(&mut self, search: bool) {
        if !self.retire_previous_words() {
            return;
        }
        let Some(path) = self.path.clone().filter(|_| self.index_words) else {
            self.words_parked = None;
            return;
        };
        if let Some((parked_path, accounts, searched)) = &self.words_parked {
            let account_gone = accounts.iter().any(|a| self.mailbox.account(*a).is_none());
            // The search left in the box when it was parked is answered without it (a rule or a
            // command working the list out again): only a new one brings it back (#2883 review).
            let search = search && *searched != self.view.search;
            if !search && !account_gone && *parked_path == path && self.words.is_none() {
                return;
            }
            self.words_parked = None;
        }
        let mut words = self.words.take().unwrap_or_else(|| {
            crate::words::Words::open(&path, self.mailbox.messages.values().filter(|m| crate::words::on_disk(&self.mailbox, m)).cloned().collect())
        });
        // Also once the background is done: what came while it read is looked at then.
        if search || words.account_gone(&self.mailbox) || (!words.building() && !words.complete()) {
            words.in_step(&self.mailbox, &|m, budget| self.kept_text_within(m, budget));
        }
        self.words = Some(words);
    }

    /// The search in view, answered from the word index for the messages in view it holds as
    /// they are (R6.2): whether each matches. A word finds the messages holding a word that starts
    /// with it, in the parts its keyword names; what the index doesn't hold (`is:`, dates,
    /// categories) is looked at on the message, which is in memory. A phrase is checked on the
    /// message itself, its text read from disk when it is kept there, within
    /// [`Session::search_time`]: what that leaves unread doesn't match and is counted (the
    /// second number). Messages the index hasn't got (being read in the background) are left out,
    /// to be searched as without an index.
    /// What the index can't say, and the message's body must, is worked out within `budget`
    /// (`Message::shown_within`); a message it can't be for is left to the list to search, which
    /// counts it when it can't either.
    #[cfg(not(target_arch = "wasm32"))]
    fn search_words(&self, budget: &mut mailcraft_model::shown::ShownBudget<'_>) -> (std::collections::HashMap<Id, bool>, usize) {
        use std::cell::Cell;

        use mailcraft_model::search::{Need, Read};
        let mut decided = std::collections::HashMap::new();
        let query = self.search_query();
        let Some(words) = self.words.as_ref().filter(|_| !query.is_empty()) else { return (decided, 0) };
        let mut verify: Vec<Id> = Vec::new();
        {
            let guard = words.lock();
            let Some(index) = guard.as_ref() else { return (decided, 0) };
            let sets: Vec<Option<crate::words::Bits>> =
                (0..query.len()).map(|i| query.words_of(i).map(|(fields, w)| index.matching(w, fields))).collect();
            // (The messages in view from the folders' own lists, counted before the search; a search
            // of every mailbox walks the messages in place, building no list at each letter, #2594.)
            // What the index says of term `i` for `m`; `unread_phrase`: a phrase was taken to be there.
            let known = |m: &Message, slot, unread_phrase: &Cell<bool>, i: usize| {
                let set = sets.get(i)?.as_ref()?;
                if !set.has(slot) {
                    return Some(false);
                }
                // A whole address (#301): its words only narrow the messages down, and the
                // address itself is looked at on each.
                if query.is_address_term(i) {
                    return None;
                }
                let (fields, w) = query.words_of(i)?;
                if w.len() <= 1 {
                    return Some(true);
                }
                // A phrase: its words one after another, looked at on the message.
                if fields & mailcraft_model::words::BODY != 0 && crate::words::body_on_disk(m) {
                    unread_phrase.set(true);
                    return Some(true);
                }
                None
            };
            let mut settle = |m: &Message, hit: Option<bool>, unread_phrase: bool| {
                // Said to be there before it was looked at: the whole query is looked at on
                // the text as it is (a phrase that is there may make a `-` term fail).
                if unread_phrase {
                    verify.push(m.id);
                } else if let Some(hit) = hit {
                    decided.insert(m.id, hit);
                }
            };
            // Those whose HTML must be laid out to tell whether they have attachments: worked out
            // after the others, the newest first, as the list does with what it works out.
            let mut costly = Vec::new();
            for m in crate::list::messages_in_view(self) {
                let Some(slot) = index.slot_of(m.id) else { continue };
                let (unread_phrase, waits) = (Cell::new(false), Cell::new(false));
                let read = |need: Need| {
                    waits.set(need.files);
                    if need.files { Read::default() } else { Read::within(m, need, budget) }
                };
                let hit = query.matches_within(m, |at| self.offset_at(at), |i| known(m, slot, &unread_phrase, i), read);
                if waits.get() {
                    costly.push((m, slot));
                } else {
                    settle(m, hit, unread_phrase.get());
                }
            }
            costly.sort_unstable_by_key(|(m, _)| std::cmp::Reverse((crate::list::when(m), m.id)));
            for (m, slot) in costly {
                let unread_phrase = Cell::new(false);
                let read = |need| Read::within(m, need, budget);
                let hit = query.matches_within(m, |at| self.offset_at(at), |i| known(m, slot, &unread_phrase, i), read);
                settle(m, hit, unread_phrase.get());
            }
        }
        let mut unread = 0;
        for id in verify {
            // (Within the search's budget too: what the pane shows of it is worked out to look.)
            let hit = if (budget.out_of_time)() {
                None
            } else {
                match self.loaded_message_where(id, |_| false) {
                    Ok(m) => query.matches_within(&m, |at| self.offset_at(at), |_| None, |need| Read::within(&m, need, budget)),
                    Err(_) => Some(false),
                }
            };
            unread += usize::from(hit.is_none());
            decided.insert(id, hit.unwrap_or(false));
        }
        (decided, unread)
    }

    /// How far the word index a search answers from has got.
    pub fn word_index(&self) -> WordIndex {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(words) = &self.words {
            return match words.progress() {
                Some((done, total)) => WordIndex::Building { done, total },
                None if words.complete() => WordIndex::Complete,
                // Done reading, with what came while it read still to be looked at (when the
                // list is next worked out): nothing to count.
                None => WordIndex::Building { done: 0, total: 0 },
            };
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.words_retiring.is_some() && self.index_words && self.path.is_some() {
            return WordIndex::Building { done: 0, total: 0 };
        }
        WordIndex::Off
    }

    /// Wait until the word index holds the mailbox as it is now (started if it wasn't), for as
    /// long as that takes: for the bench and tests, never the window.
    pub fn wait_for_word_index(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.words_parked = None;
            for _ in 0..8 {
                self.words_in_step(false);
                if let Some(words) = &mut self.words_retiring {
                    words.wait();
                    self.words_in_step(false);
                }
                let Some(words) = &mut self.words else { return };
                words.wait();
                self.words_in_step(true);
                if self.words.as_ref().is_none_or(|w| !w.building()) {
                    return;
                }
            }
        }
    }

    /// Drop the in-memory word index while keeping its file on disk, and park it so non-search
    /// list refreshes do not immediately reopen it. Advances non-blocking maintenance if the
    /// background finished reading or an account was removed, and preserves account-removal
    /// evidence across repeated calls while parked. Returns `false` if a command or an index build
    /// is still in progress.
    pub fn let_go_of_words(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // (Not held back by a search's `search_pass`: that is kept until the list changes,
            // and the index reads no message into memory; #2883 review.)
            if self.swaps.is_some() || !self.retire_previous_words() {
                return false;
            }
            // If already parked for this mailbox, preserve account-removal evidence across
            // repeated calls: if an account from the earlier snapshot was removed, kick off
            // non-blocking reopen/cleanup instead of overwriting the snapshot.
            if self.words.is_none()
                && let Some((parked_path, accounts, _)) = &mut self.words_parked
                && self.path.as_ref() == Some(parked_path)
            {
                if accounts.iter().any(|a| self.mailbox.account(*a).is_none()) {
                    self.words_parked = None;
                    self.list_cache = None;
                    self.words_in_step(false);
                } else {
                    for a in &self.mailbox.accounts {
                        if !accounts.contains(&a.id) {
                            accounts.push(a.id);
                        }
                    }
                    return true;
                }
            }
            // The current mailbox's index can still be reading. Park it on a later tick.
            if self.words.as_ref().is_some_and(crate::words::Words::building) {
                return false;
            }
            if let Some(mut words) = self.words.take()
                && (!words.complete() || words.account_gone(&self.mailbox))
            {
                words.in_step(&self.mailbox, &|m, budget| self.kept_text_within(m, budget));
                if words.building() || !words.complete() || words.account_gone(&self.mailbox) {
                    self.words = Some(words);
                    return false;
                }
            }
            self.words_parked = self
                .path
                .as_ref()
                .filter(|_| self.index_words)
                .map(|p| (p.clone(), self.mailbox.accounts.iter().map(|a| a.id).collect(), self.view.search.clone()));
            true
        }
        #[cfg(target_arch = "wasm32")]
        {
            true
        }
    }

    /// Allow a word index parked by [`Session::let_go_of_words`] to reopen on the next step.
    /// Invalidates the cached list only when transitioning from parked to awake so visible frames
    /// do not rebuild the list unnecessarily.
    pub fn wake_words(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.words_parked.take().is_some() {
            self.list_cache = None;
        }
    }

    /// Counts the times the word index's background finished: a list searched before it did is
    /// worked out again.
    fn words_finished(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(words) = &self.words {
            return words.finished();
        }
        0
    }

    /// The word index this session keeps, if any.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn words(&self) -> Option<&crate::words::Words> {
        self.words.as_ref()
    }

    /// The text of message `m` the word index reads ([`crate::words::body_text_within`]), its text
    /// and HTML read from where they are kept outside memory (also when reading the text failed
    /// before, and the message says so in its place); `None` when `budget` is spent.
    #[cfg(not(target_arch = "wasm32"))]
    fn kept_text_within(&self, m: &Message, budget: &mut mailcraft_model::shown::ShownBudget<'_>) -> Option<String> {
        crate::words::body_text_within(m, &|r| self.fetch(r).ok().map(|bytes| bytes.to_vec()), budget)
    }

    // ---- content that isn't in memory ----

    /// Where content comes from: what the host set, else the content folder beside the mailbox
    /// file (`crate::store`), where this build has one.
    fn source(&self) -> Option<Arc<dyn crate::io::ContentSource>> {
        if let Some(source) = &self.content_source {
            return Some(source.clone());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let beside: Option<Arc<dyn crate::io::ContentSource>> = Some(Arc::new(crate::store::Content));
        #[cfg(target_arch = "wasm32")]
        let beside = None;
        beside
    }

    fn content_origin(&self) -> Result<(&std::path::Path, Arc<dyn crate::io::ContentSource>), CmdError> {
        let kept_nowhere = || CmdError::Failed("the mailbox isn't kept in a file, so content outside memory can't be read".into());
        let path = self.path.as_deref().ok_or_else(kept_nowhere)?;
        let source = self.source().ok_or_else(kept_nowhere)?;
        Ok((path, source))
    }

    /// Fetch what `r` names from the source.
    fn fetch(&self, r: &ContentRef) -> Result<Arc<Vec<u8>>, CmdError> {
        let (path, source) = self.content_origin()?;
        source.fetch(path, r).map_err(CmdError::Failed)
    }

    /// Whether `r`, which couldn't be fetched, is surely gone for good ([`crate::io::ContentSource::gone`]).
    pub(crate) fn is_gone(&self, r: &ContentRef) -> bool {
        self.content_origin().is_ok_and(|(path, source)| source.gone(path, r))
    }

    /// Prepare an attachment read that the desktop can execute off the UI thread.
    pub fn attachment_reader(&self, attachment: &Attachment) -> Result<impl Fn() -> Result<Arc<Vec<u8>>, CmdError> + Send + Sync + use<>, CmdError> {
        let stored = match attachment.kept.filter(|_| attachment.data.is_empty()) {
            Some(reference) => {
                let (path, source) = self.content_origin()?;
                Some((path.to_path_buf(), source, reference))
            }
            None => None,
        };
        let memory = attachment.data.clone();
        Ok(move || match &stored {
            Some((path, source, reference)) => source.fetch(path, reference).map_err(CmdError::Failed),
            None => Ok(memory.clone()),
        })
    }

    /// The bytes of one part of a message: from memory when they are there, else from where the
    /// mailbox keeps them (the content folder beside its file on the desktop). The one way to
    /// the bytes of an attachment, wherever they are. An error names what is wrong: no such
    /// message or part, or a part whose file is missing or damaged.
    pub fn content(&self, message: Id, part: Part) -> Result<Arc<Vec<u8>>, CmdError> {
        let m = self.mailbox.message(message).ok_or_else(|| failed!("no message with id {id}", id = message))?;
        let kept = m.kept.as_deref().filter(|k| !k.failed);
        match part {
            Part::Text => match kept.and_then(|k| k.text).filter(|_| m.body.text.is_empty()) {
                Some(r) => self.fetch(&r),
                None => Ok(Arc::new(m.body.text.as_bytes().to_vec())),
            },
            Part::Html => match kept.and_then(|k| k.html).filter(|_| m.body.html.is_none()) {
                Some(r) => self.fetch(&r),
                None => Ok(Arc::new(m.body.html.as_deref().unwrap_or("").as_bytes().to_vec())),
            },
            Part::Hidden => match kept.and_then(|k| k.hidden).filter(|_| m.hidden_text.is_empty()) {
                Some(r) => self.fetch(&r),
                None => Ok(Arc::new(m.hidden_text.as_bytes().to_vec())),
            },
            Part::Attachment(i) => {
                let a = m.attachments.get(i).ok_or_else(|| failed!("the message has no attachment {index}", index = i))?;
                match a.kept.filter(|_| a.data.is_empty()) {
                    Some(r) => self.fetch(&r),
                    None => Ok(a.data.clone()),
                }
            }
            Part::Original => {
                let o = m.original.as_ref().filter(|o| o.is_there()).ok_or_else(|| failed!("message {id} keeps no original", id = message))?;
                match o.kept.filter(|_| o.data.is_empty()) {
                    Some(r) => self.fetch(&r),
                    None => Ok(o.data.clone()),
                }
            }
            Part::Headers => match m.header_block.kept.filter(|_| m.header_block.data.is_empty()) {
                Some(r) => self.fetch(&r),
                None => Ok(m.header_block.data.clone()),
            },
        }
    }

    /// Read an attachment the owner opens or saves. Older mailbox indexes lack the meeting
    /// classification, so remember it from this read without keeping the attachment in memory.
    pub fn read_attachment(&mut self, id: Id, index: usize) -> Result<Arc<Vec<u8>>, CmdError> {
        let bytes = self.content(id, Part::Attachment(index))?;
        if let Some(old) = self.mailbox.messages.get(&id)
            && let Some(reference) =
                old.attachments.get(index).filter(|a| !a.is_loaded() && a.kept_meeting.is_none() && a.is_calendar()).and_then(|a| a.kept)
            && let Some(meeting) = crate::columns::read_meeting(&bytes)
        {
            let matches = |a: &Attachment| a.kept == Some(reference) && !a.is_loaded() && a.kept_meeting.is_none() && a.is_calendar();
            let remember = |m: &Message| {
                if !m.attachments.iter().any(matches) {
                    return None;
                }
                let mut copy = m.clone();
                for a in copy.attachments.iter_mut().filter(|a| matches(a)) {
                    a.kept_meeting = Some(meeting);
                }
                Some(copy)
            };
            let old = old.clone();
            if let Some(copy) = remember(&old) {
                self.put_message(id, copy);
                self.revise_step_messages(id, &old, remember);
                self.list_due();
                self.dirty = true;
            }
        }
        Ok(bytes)
    }

    /// Message `m` with its header block in memory (HS), for what shows or writes its header
    /// whole: View Source, an export, a copy put elsewhere. A block that can't be read is
    /// unavailable: the message is as it is without it, with a line in the log.
    pub(crate) fn with_header_block(&self, m: Arc<Message>) -> Arc<Message> {
        if m.header_block.is_loaded() {
            return m;
        }
        match self.content(m.id, Part::Headers).map(|bytes| mailcraft_model::HeaderBlock::read(&bytes)) {
            Ok(Some(block)) => {
                let mut copy = Message::clone(&m);
                copy.header_block = block;
                Arc::new(copy)
            }
            Ok(None) => {
                log::warn!("message {}: its header lines are damaged; it is written without them", m.id);
                m
            }
            Err(e) => {
                log::warn!("message {}: its header lines couldn't be read ({e}); it is written without them", m.id);
                m
            }
        }
    }

    /// A copy of message `id` with its body and the attachments `pick` chooses in memory (the
    /// message itself when nothing had to be fetched), without changing the mailbox: for what
    /// writes a message out (MIME to send or export, a forward).
    pub fn loaded_message_where(&self, id: Id, pick: impl Fn(&Attachment) -> bool) -> Result<Arc<Message>, CmdError> {
        let m = self.mailbox.messages.get(&id).ok_or_else(|| failed!("no message with id {id}", id))?;
        self.loaded_where(m, pick)
    }

    /// The same of `m`, a message of the mailbox or of a step of Undo.
    pub(crate) fn loaded_where(&self, m: &Arc<Message>, pick: impl Fn(&Attachment) -> bool) -> Result<Arc<Message>, CmdError> {
        if !m.body_is_kept() && m.attachments.iter().all(|a| a.is_loaded() || !pick(a)) {
            return Ok(m.clone());
        }
        let mut copy = Message::clone(m);
        loaded_into(&mut copy, |part| self.content(m.id, part), &pick)?;
        Ok(Arc::new(copy))
    }

    /// A copy of message `id` with what a reply quotes in memory: its body, and the pictures its
    /// HTML shows in place (`cid:`). Its other attachments stay where they are. A text that couldn't
    /// be read before is tried again; the copy says so in its place when it still can't be
    /// ([`crate::says_unavailable`]), for the reply not to quote. Where nothing is quoted (`quoted`
    /// is false) nothing of it has to be readable: what can't be read is left out.
    pub fn loaded_for_reply(&self, id: Id, quoted: bool) -> Result<Arc<Message>, CmdError> {
        let failed = self.mailbox.messages.get(&id).filter(|m| m.kept.as_deref().is_some_and(|k| k.failed));
        let m = match failed.and_then(|m| self.text_read_again(m).ok()) {
            Some(again) => Arc::new(again),
            None => match (self.loaded_message_where(id, |_| false), self.mailbox.messages.get(&id)) {
                (Err(_), Some(m)) if !quoted => m.clone(),
                (loaded, _) => loaded?,
            },
        };
        if !quoted {
            return Ok(m);
        }
        let ids = shown_ids(m.body.html.as_deref().unwrap_or(""));
        if m.attachments.iter().all(|a| a.is_loaded() || !shown_in(&ids, a)) {
            return Ok(m);
        }
        let mut copy = Message::clone(&m);
        loaded_into(&mut copy, |part| self.content(id, part), &|a| shown_in(&ids, a))?;
        Ok(Arc::new(copy))
    }

    /// [`Session::loaded_message_where`] with every attachment, and the bytes a Digitally signed
    /// or Encrypted message came as (#30), which is what writing it whole writes. An original
    /// that can't be read is no reason to keep the message from going anywhere: the copy is
    /// without it then (built from the parts, as before it was kept), with a line in the log;
    /// unless its parts are only a note, the message being in those bytes alone (one kept
    /// Encrypted, or sent so).
    ///
    /// A text that couldn't be read before ([`mailcraft_model::KeptBody::failed`]) is read again, and
    /// is an error when it still can't be: what the message says in its place is never the
    /// message, so it is never sent, put on a server, exported or written over.
    pub fn loaded_message(&self, id: Id) -> Result<Arc<Message>, CmdError> {
        let m = self.mailbox.messages.get(&id).ok_or_else(|| failed!("no message with id {id}", id))?;
        let m = if m.kept.as_deref().is_some_and(|k| k.failed) {
            let mut again = self.text_read_again(m)?;
            loaded_into(&mut again, |part| self.content(id, part), &|_| true)?;
            Arc::new(again)
        } else {
            self.loaded_message_where(id, |_| true)?
        };
        self.with_original(id, m, true)
    }

    /// [`Session::loaded_message`] for a copy of the whole mailbox (File › Save As, an export of
    /// it): a text that can't be read says so in its place there too, so that one lost for good
    /// never keeps the rest from being copied. The mailbox itself is as it was.
    ///
    /// The copy doesn't name what is missing, so nothing there tells it from the message: one that
    /// was to be sent, or to go up as a draft, is marked in what the file keeps, which every
    /// version goes by, as one with only a part of it here ([`Message::incomplete`]): Send Again
    /// and Open Draft refuse it, it is put on no server, and the original of one moved or copied out
    /// of another account stays where it is. In an Outbox it is held too, and a draft no longer
    /// waits to go up.
    pub(crate) fn loaded_for_copy(&self, id: Id) -> Result<Arc<Message>, CmdError> {
        let m = self.mailbox.message(id).ok_or_else(|| failed!("no message with id {id}", id))?;
        let goes = self.goes(m);
        if let Ok(whole) = if goes { self.loaded_to_send(id) } else { self.loaded_message(id) } {
            return Ok(whole);
        }
        // (Nothing may have looked for its text before: this is then the first to miss it.)
        let copy = match self.loaded_message_where(id, |_| true) {
            Err(_) if m.body_is_kept() => self.loaded_in_part(id, m)?,
            read => read?,
        };
        let copy = self.with_original(id, copy, false)?;
        if !goes {
            return Ok(copy);
        }
        let mut copy = Arc::unwrap_or_clone(copy);
        self.mark_part_in_copy(&mut copy);
        Ok(Arc::new(copy))
    }

    /// Whether `m` is to be sent, to go up as a draft, or to take the place of another copy of it
    /// ([`Session::replaces_another`]).
    fn goes(&self, m: &Message) -> bool {
        self.in_outbox(m) || m.server_draft.as_ref().is_some_and(|d| d.pending) || self.replaces_another(m)
    }

    /// Whether `m` waits to be put on its account's server, or its original on another account's
    /// server goes once it is safe here (#451).
    fn replaces_another(&self, m: &Message) -> bool {
        use mailcraft_model::{Pending, Queued};
        m.moving_out.is_some()
            || self.mailbox.queued.iter().any(|q| matches!(q, Queued::PlaceMessage { message, .. } if *message == m.id))
            || self.mailbox.pending.iter().any(|p| matches!(p, Pending::Move { account, message, .. } if *message == m.id && *account != m.account))
    }

    fn in_outbox(&self, m: &Message) -> bool {
        self.mailbox.folder(m.folder).is_some_and(|f| f.kind == mailcraft_model::FolderKind::Outbox)
    }

    /// Mark `copy`, a message that goes ([`Session::goes`]) in a copy of the mailbox that hasn't all
    /// of it, as [`Session::loaded_for_copy`] says. Whether that holds back something that would go.
    fn mark_part_in_copy(&self, copy: &mut Message) -> bool {
        let state = |m: &Message| (m.incomplete, !m.on_hold(), m.server_draft.as_ref().is_some_and(|d| d.pending));
        let was = state(copy);
        copy.incomplete = true;
        if self.in_outbox(copy) {
            // (One handed to a server already is held by the next run, which says that it may have
            // gone; one held for another reason keeps that.)
            if !copy.sending && (!copy.on_hold() || copy.held == crate::cmd::graph_send::UNREADABLE_HELD) {
                copy.held = crate::cmd::graph_send::UNREADABLE_COPY_HELD.to_string();
            }
        } else if let Some(draft) = copy.server_draft.as_mut() {
            draft.pending = false;
        }
        state(copy) != was
    }

    /// Message `m` with what can be read of its body, for a copy: a text that can't says so in its
    /// place, HTML that can't is left out. Its attachments are all in it, or it is an error.
    fn loaded_in_part(&self, id: Id, m: &Message) -> Result<Arc<Message>, CmdError> {
        let mut copy = Message::clone(m);
        if let Some(kept) = copy.kept.take() {
            if kept.text.is_some() && copy.body.text.is_empty() {
                copy.body.text = self.content(id, Part::Text).map_or_else(|_| crate::store_placeholder().to_string(), |text| text_of(&text));
            }
            if kept.html.is_some() && copy.body.html.is_none() {
                copy.body.html = self.content(id, Part::Html).ok().map(|html| text_of(&html));
            }
            if kept.hidden.is_some()
                && copy.hidden_text.is_empty()
                && let Ok(hidden) = self.content(id, Part::Hidden)
            {
                copy.hidden_text = text_of(&hidden);
            }
        }
        loaded_into(&mut copy, |part| self.content(id, part), &|_| true)?;
        Ok(Arc::new(copy))
    }

    /// [`Session::loaded_message`] for a message about to be sent or to go up as a draft: also an
    /// error when the bytes it is kept as (#30) can't be read, which may be all there is of it, and
    /// when what it says in place of its text is all this mailbox has (a copy of another).
    pub(crate) fn loaded_to_send(&self, id: Id) -> Result<Arc<Message>, CmdError> {
        let whole = self.loaded_message(id)?;
        if crate::says_unavailable(&whole) {
            return Err(CmdError::Failed(crate::store_placeholder().into()));
        }
        if whole.original.is_none() && self.mailbox.message(id).is_some_and(|m| m.original.is_some()) {
            return Err(CmdError::Failed("the message as it was kept can't be read just now, so it stays held".into()));
        }
        Ok(whole)
    }

    /// Message `m`, whose text or HTML couldn't be read before, with them read now from where they
    /// are still named; an error when they still can't be.
    fn text_read_again(&self, m: &Message) -> Result<Message, CmdError> {
        let mut copy = Message::clone(m);
        let Some(kept) = copy.kept.take() else { return Ok(copy) };
        let noted = copy.body.text == crate::store_placeholder();
        // (Where what is missing was isn't known.)
        if kept.text.is_none() && (noted || kept.html.is_none()) {
            return Err(CmdError::Failed(crate::store_placeholder().into()));
        }
        if let Some(r) = kept.text {
            copy.body.text = text_of(&self.fetch(&r)?);
        }
        if let Some(r) = kept.html.filter(|_| copy.body.html.is_none()) {
            copy.body.html = Some(text_of(&self.fetch(&r)?));
        }
        // (What the sender hid is no hidden text when it can't be read, as in [`loaded_into`].)
        if let Some(bytes) = kept.hidden.filter(|_| copy.hidden_text.is_empty()).and_then(|r| self.fetch(&r).ok()) {
            copy.hidden_text = text_of(&bytes);
        }
        Ok(copy)
    }

    /// The text of message `id`, which couldn't be read before, can be again
    /// ([`Session::loaded_message`]): it is on disk and named, to be brought in when it is wanted, as
    /// one never asked for, instead of saying that it is unavailable until the mailbox is opened anew.
    pub(crate) fn text_is_back(&mut self, id: Id) {
        let Some(m) = self.mailbox.messages.get(&id).filter(|m| m.kept.as_deref().is_some_and(|k| k.failed)) else { return };
        let mut copy = Message::clone(m);
        if let Some(kept) = copy.kept.as_deref_mut() {
            kept.failed = false;
            if kept.text.is_some() && copy.body.text == crate::store_placeholder() {
                copy.body.text = String::new();
            }
            kept.text_hash = mailcraft_model::text_hash(&copy.body.text);
        }
        self.put_message(id, copy);
        self.display_failed.remove(&id);
        self.loads += 1;
    }

    /// `m`, message `id` with its parts in memory, with its header block and the bytes it came as
    /// (#30) too. Without those when they can't be read; an error instead, when `strict`, for one
    /// whose parts are only a note.
    fn with_original(&self, id: Id, m: Arc<Message>, strict: bool) -> Result<Arc<Message>, CmdError> {
        let m = self.with_header_block(m);
        if m.original.as_ref().is_none_or(|o| o.is_loaded()) {
            return Ok(m);
        }
        let mut copy = Message::clone(&m);
        match self.content(id, Part::Original) {
            Ok(bytes) => {
                if let Some(o) = copy.original.as_mut() {
                    (o.data, o.kept) = (bytes, None);
                }
            }
            Err(e) => {
                // (Kept Encrypted, or sent so: `encrypt` stays on the copy in Sent Items.)
                if strict && (m.sealed_draft || m.encrypt == Some(true)) {
                    self.want_original(id);
                    return Err(e);
                }
                log::warn!("message {id}: the bytes it came as couldn't be read ({e}); it is written from its parts and asked for again");
                copy.original = None;
                self.want_original(id);
            }
        }
        Ok(Arc::new(copy))
    }

    /// [`Session::loaded_message`] for a copy of the whole mailbox (File › Save Mailbox As): what
    /// can't be read is no reason to have no copy. Each part that couldn't be is counted in
    /// `gaps`, for the copy to say so, and reads there as at opening: the notice in place of the
    /// text, an attachment by its name with nothing in it, and a message its server still has whole
    /// is downloaded again by whoever opens the copy. One that goes ([`Session::goes`]) is marked as
    /// [`Session::loaded_for_copy`] marks it. A draft its server has as it is here is downloaded
    /// again too (#3282), any other draft marked as only a part. The mailbox itself is as it was. Never for
    /// saving the mailbox where it is kept: there what can't be read stays named.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn message_for_copy(&self, id: Id, gaps: &CopyGaps) -> Result<Arc<Message>, CmdError> {
        let m = self.mailbox.messages.get(&id).ok_or_else(|| failed!("no message with id {id}", id))?;
        let failed = m.kept.as_deref().is_some_and(|k| k.failed);
        // (One that says what stands in place of its text, from a copy of another mailbox, isn't whole.)
        if m.is_loaded() && !failed && m.header_block.is_loaded() && !(crate::says_unavailable(m) && self.goes(m)) {
            return Ok(m.clone());
        }
        let missed = || gaps.files.set(gaps.files.get().saturating_add(1));
        let read = |r: &ContentRef| self.fetch(r).inspect_err(|_| missed()).ok();
        let mut copy = Message::clone(m);
        let mut lost = false;
        if let Some(kept) = m.kept.as_deref() {
            // (As `store::prepare` has it: the HTML goes with the text it was kept with.)
            let text = kept.text.filter(|_| m.body.text.is_empty() || (kept.failed && m.body.text == crate::store_placeholder()));
            let same_text = text.is_some() || kept.same_text(&m.body.text);
            if let Some(r) = text {
                let bytes = read(&r);
                lost |= bytes.is_none();
                copy.body.text = bytes.map_or_else(|| crate::store_placeholder().to_string(), |b| text_of(&b));
            }
            if let Some(r) = kept.html.filter(|_| same_text && m.body.html.is_none()) {
                copy.body.html = read(&r).map(|b| text_of(&b));
                lost |= copy.body.html.is_none();
            }
            if let Some(r) = kept.hidden.filter(|_| same_text && m.hidden_text.is_empty())
                && let Some(hidden) = read(&r)
            {
                copy.hidden_text = text_of(&hidden);
            }
            copy.kept = None;
        }
        for a in copy.attachments.iter_mut().filter(|a| !a.is_loaded()) {
            match a.kept.take().and_then(|r| read(&r)) {
                Some(bytes) => (a.data, a.kept_meeting) = (bytes, None),
                None => lost = true,
            }
        }
        if let Some(o) = copy.original.as_mut().filter(|o| !o.is_loaded()) {
            match o.kept.take().and_then(|r| read(&r)) {
                Some(bytes) => o.data = bytes,
                None => copy.original = None,
            }
        }
        let copy = self.with_header_block(Arc::new(copy));
        if !copy.header_block.is_loaded() {
            missed();
        }
        // (What goes may be all in the bytes it is kept as, #30, as [`Session::loaded_to_send`] has it.)
        let part = (lost || crate::says_unavailable(&copy) || (copy.original.is_none() && m.original.is_some())) && self.goes(m);
        if !lost && !part {
            return Ok(copy);
        }
        let mut copy = Arc::unwrap_or_clone(copy);
        if part {
            if self.mark_part_in_copy(&mut copy) {
                gaps.held.set(gaps.held.get().saturating_add(1));
            }
            return Ok(Arc::new(copy));
        }
        let kind = self.mailbox.account(copy.account).map(|a| a.kind);
        // (A draft no server gives again would be written on, and sent, with an empty file.)
        if !crate::cmd::mail::check_again::content_lost(kind, &mut copy, |_| true) {
            copy.incomplete |= copy.draft;
        }
        Ok(Arc::new(copy))
    }

    /// [`Session::loaded_message`] as it is written as an Internet message (an export, a copy put
    /// on a server). Mail not split with its hops kept ([`Message::hops_kept`], #2059) leaves its
    /// verdicts and Exchange's stamps behind, as a copy put on another server does: its block may
    /// be one lost (unreadable, read as none, or split again without it) with the server's hop
    /// in it, and read back as fresh mail its verdicts would stand above a sender's hop.
    ///
    /// One that says what stands in place of its text ([`crate::says_unavailable`]) is an error: in
    /// a copy of a mailbox nothing else marks it.
    pub(crate) fn loaded_to_write(&self, id: Id) -> Result<Arc<Message>, CmdError> {
        let m = self.loaded_message(id)?;
        if crate::says_unavailable(&m) {
            return Err(failed!(
                "the text of “{subject}” can't be read on this computer, so it can't be saved as a message",
                subject = crate::cmd::compose::subject_of(&m)
            ));
        }
        if m.hops_kept {
            return Ok(m);
        }
        let mut copy = Message::clone(&m);
        mailcraft_model::auth_results::forget_stamps(&mut copy);
        Ok(Arc::new(copy))
    }

    /// Whether every part of `m` can be read here: what is in memory, and what the mailbox keeps
    /// outside it read back whole (checked against its length and SHA-256). The server's copy of
    /// a message moved to this computer goes only then (#451): a body or a file whose content
    /// went missing would be lost everywhere.
    pub(crate) fn readable_whole(&self, m: &Message) -> bool {
        let Some(kept) = m.kept.as_deref() else { return self.files_readable(m) };
        if kept.failed {
            return false;
        }
        let text = kept.text.filter(|_| m.body.text.is_empty());
        let html = kept.html.filter(|_| m.body.html.is_none());
        // (What the sender hid is not needed whole: without it there is no hidden text.)
        text.into_iter().chain(html).all(|r| self.fetch(&r).is_ok()) && self.files_readable(m)
    }

    /// Whether the bytes message `m` came as (#30) are whole on the disk here: read back from
    /// their file now (not from a copy kept in memory), or in memory while the mailbox file is
    /// known to hold the mailbox as it is (`saved`, [`Session::file_is_current`]). A copy
    /// something was moved out of goes on it, so bytes in memory alone, which a failed save or a
    /// crash would lose, never count.
    pub(crate) fn original_readable(&self, m: &Message, saved: bool) -> bool {
        let fresh = |r: &ContentRef| {
            let (Some(path), Some(source)) = (self.path.as_deref(), self.source()) else { return false };
            source.fetch_fresh(path, r).is_ok()
        };
        let saved = saved && self.file_is_current();
        m.original.as_ref().is_some_and(|o| (saved && !o.data.is_empty()) || o.kept.as_ref().is_some_and(fresh))
    }

    /// [`Session::readable_whole`] but for the bytes a protected message came as (#30), which
    /// [`Session::held_for_original`] answers for: what a copy is made of when nothing else can
    /// hold them.
    pub(crate) fn parts_readable(&self, m: &Message) -> bool {
        let mut parts = Message::clone(m);
        parts.original = None;
        self.readable_whole(&parts)
    }

    /// Whether every attachment of `m` that isn't in memory, and its original, can be read back whole.
    fn files_readable(&self, m: &Message) -> bool {
        // (And the bytes a Digitally signed or Encrypted message came as, #30: the copy put
        // elsewhere is made of them.)
        let original = m.original.as_ref().and_then(|o| o.kept.filter(|_| o.data.is_empty()));
        m.attachments.iter().filter_map(|a| a.kept.filter(|_| a.data.is_empty())).chain(original).all(|r| self.fetch(&r).is_ok())
    }

    /// What a copy of `m` put on another server is made of ([`Session::loaded_to_write`]), or
    /// `None` while it waits: the bytes a protected message came as (#30) couldn't be read in that
    /// one read, and the copy it is being moved out of may hold them
    /// ([`crate::cmd::mail::check_again::source_may_hold`]). That copy is asked for them first
    /// ([`Session::ask_for_lost_originals`]), and goes only once nothing can be lost with it:
    /// made of its parts the copy would be taken for the message. An error for a message to be
    /// Encrypted that isn't yet, wherever it was moved from or queued by: this is the one way a message
    /// of the mailbox is put on a server otherwise than by sending it or saving it as a draft.
    pub(crate) fn placeable(&self, m: &Message) -> Result<Option<Arc<Message>>, CmdError> {
        let whole = self.loaded_to_write(m.id)?;
        if clear_to_be_encrypted(&whole) {
            return Err(crate::cmd::fail(CLEAR_TO_BE_ENCRYPTED));
        }
        let fell_back = m.original.is_some() && whole.original.is_none();
        Ok((!fell_back || !crate::cmd::mail::check_again::source_may_hold(&self.mailbox, m.id)).then_some(whole))
    }

    /// Why message `m`, moved elsewhere, waits for the bytes it came as (#30), when it does
    /// ([`Session::held_for_original`]), and what the owner is told of it, once for each why
    /// ([`Session::first_told_held`]).
    /// `None` when it doesn't wait; `Some(None)` when it was said already.
    pub(crate) fn held_notice(&self, m: &Message) -> Option<Option<String>> {
        if !self.held_for_original(m) {
            return None;
        }
        let why = if m.original_no_room > 0 {
            Held::NoRoom
        } else if m.original_tries >= mailcraft_model::ORIGINAL_TRIES {
            Held::NotGiven
        } else {
            Held::Asked
        };
        if !self.first_told_held(m.id, why) {
            return Some(None);
        }
        let subject: String = m.subject.chars().filter(|c| !c.is_control()).take(80).collect();
        Some(Some(match why {
            Held::Asked => {
                format!("\"{subject}\" waits to go: the bytes it came as can't be read on this computer, and are asked for from where it came")
            }
            Held::NotGiven => {
                format!(
                    "\"{subject}\" waits to go: the server it came from didn't give the bytes it came as, and the copy there stays; Check again asks once more"
                )
            }
            Held::NoRoom => format!(
                "\"{subject}\" waits to go: there is no room on this computer for the bytes it came as, and the copy where it came from stays; Check again asks once more"
            ),
        }))
    }

    /// Whether message `m`, moved elsewhere, waits for the bytes it came as (#30): they can't be
    /// read here, and the copy it is being moved out of may hold them. Asked for from there
    /// ([`Session::want_original`]).
    pub(crate) fn held_for_original(&self, m: &Message) -> bool {
        let Some(r) = m.original.as_ref().filter(|o| o.data.is_empty()).and_then(|o| o.kept) else { return false };
        let held = crate::cmd::mail::check_again::source_may_hold(&self.mailbox, m.id) && self.fetch(&r).is_err();
        if held {
            self.want_original(m.id);
        }
        held
    }

    /// The document of the calendar server's event `e` isn't here: it is fetched again with the
    /// account's next reads, whatever its ETag ([`crate::cmd::dav_sync`]).
    pub(crate) fn want_document(&self, e: &mailcraft_model::Event) {
        // (Without a mailbox file there is no place to keep it.)
        if self.path.is_some()
            && let Ok(mut wanted) = self.dav_wanted.lock()
            && wanted.len() < mailcraft_model::dav_down::MAX_KNOWN
        {
            wanted.insert((e.origin.account, crate::cmd::dav_sync::resource_of(&e.origin.id).to_string()), crate::cmd::dav_sync::WANTED_READS);
        }
    }

    /// Message `id`'s original couldn't be read (#30): it is asked for again at the next command
    /// ([`Session::ask_for_lost_originals`]).
    pub(crate) fn want_original(&self, id: Id) {
        if let Ok(mut lost) = self.lost_originals.lock()
            && lost.len() < crate::cmd::imap_again::MAX_AGAIN
            && !lost.contains(&id)
        {
            lost.push(id);
        }
    }

    /// What was said of message `id` waiting for the bytes it came as (#30) is said again when it
    /// waits again: Check again asked once more.
    pub(crate) fn forget_told_held(&self, id: Id) {
        if let Ok(mut told) = self.told_held.lock() {
            told.retain(|(said, _)| *said != id);
        }
    }

    /// Whether message `id` is said, for the first time this session, to wait for the bytes it
    /// came as (#30): said once.
    pub(crate) fn first_told_held(&self, id: Id, why: Held) -> bool {
        self.told_held.lock().is_ok_and(|mut told| told.len() < crate::cmd::imap_again::MAX_AGAIN && told.insert((id, why)))
    }

    /// Bring the body of message `id` and the attachments `pick` chooses into memory, in the
    /// mailbox itself, so that everything that reads the message finds them. Not a change to the
    /// mailbox (nothing to undo or save), though caches that read bodies see it. Returns whether
    /// anything was brought in. A body whose file couldn't be read says so in its text from then
    /// on (until the mailbox is opened again), and the error says why. What the message names
    /// for its body stays as it was: a read that failed (a file locked for a moment, memory that
    /// wasn't there) is never written back as the body, and the file stays named, to be read
    /// the next time.
    pub fn load_where(&mut self, id: Id, pick: impl Fn(&Attachment) -> bool) -> Result<bool, CmdError> {
        let Some(m) = self.mailbox.messages.get(&id) else { return Err(failed!("no message with id {id}", id)) };
        // `pick` is asked once about each attachment that is not in memory, in order: one that
        // counts (that stops after so many) can rely on it.
        let picked: Vec<bool> = m.attachments.iter().filter(|a| !a.is_loaded()).map(&pick).collect();
        if !m.body_is_kept() && !picked.contains(&true) {
            return Ok(false);
        }
        let mut copy = Message::clone(m);
        let asked = std::cell::Cell::new(0usize);
        let again = |_: &Attachment| {
            let at = asked.get();
            asked.set(at + 1);
            picked.get(at).copied().unwrap_or(false)
        };
        let loaded = loaded_into(&mut copy, |part| self.content(id, part), &again);
        if let Err(e) = &loaded
            && copy.body_is_kept()
            && let Some(kept) = copy.kept.as_deref_mut()
        {
            // Said once, in the message, instead of being asked for again every frame. Only the
            // text that is kept outside gives way to the notice (which a save takes for the
            // kept text, `store::prepare`); a short text kept in the mailbox file stays, and the
            // HTML stays named, going with the text as it now reads.
            log::warn!("message {id}: its text couldn't be read ({e})");
            kept.failed = true;
            if kept.text.is_some() && copy.body.text.is_empty() {
                copy.body.text = crate::store_placeholder().to_string();
            }
            kept.text_hash = mailcraft_model::text_hash(&copy.body.text);
        }
        // What came in before a part that failed is in memory all the same, and counted.
        let brought = in_memory(&copy).saturating_sub(in_memory(m));
        self.put_message(id, copy);
        self.loads += 1;
        self.used(id, brought);
        loaded.map(|_| true)
    }

    /// Take in bodies an opening left on disk and the host read after the window showed
    /// (`store::bodies_later`, #519): each goes into its message as the opening would have put it
    /// there, if the message still keeps that body on disk and nothing has brought it in or found
    /// it missing meanwhile. Not a change to the mailbox, and not counted as content the owner
    /// brought in (the opening's bodies never are). Returns how many messages took one.
    pub fn take_bodies(&mut self, bodies: Vec<BodyRead>) -> usize {
        // ponytail: each message taken is a new Arc, so the first save prepares it again on the
        // saver's thread (its record, and the hash of a body over 1 KB): up to the budget's bodies,
        // 256 MB, once, off the window's thread, as `load_where` has always done (0.32 s for
        // 11,617 bodies in `store_bench_tests.rs`, which a close waits for when the first change
        // comes just before it). Re-point the file's entries at the new messages if that matters.
        let mut took = 0;
        for body in bodies {
            let Some(m) = self.mailbox.messages.get(&body.id) else { continue };
            // (A text found missing says so in its place, which is never written over; its HTML
            // still comes, as an opening reads it beside a missing text.)
            let Some(kept) = m.kept.as_deref().copied() else { continue };
            let text = body.text.filter(|(r, _)| kept.text == Some(*r) && m.body.text.is_empty());
            let html = body.html.filter(|(r, _)| kept.html == Some(*r) && m.body.html.is_none());
            let hidden = body.hidden.filter(|(r, _)| kept.hidden == Some(*r) && m.hidden_text.is_empty());
            if text.is_none() && html.is_none() && hidden.is_none() {
                continue;
            }
            let mut copy = Message::clone(m);
            let mut kept = kept;
            if let Some((_, bytes)) = text {
                copy.body.text = text_of(&bytes);
                kept.text = None;
            }
            if let Some((_, bytes)) = html {
                copy.body.html = Some(text_of(&bytes));
                kept.html = None;
            }
            if let Some((_, bytes)) = hidden {
                copy.hidden_text = text_of(&bytes);
                kept.hidden = None;
            }
            // (The kept HTML goes with the text as it now reads.)
            kept.text_hash = mailcraft_model::text_hash(&copy.body.text);
            copy.kept = (!kept.is_empty()).then(|| Box::new(kept));
            self.put_message(body.id, copy);
            took += 1;
        }
        if took > 0 {
            self.loads += 1;
        }
        took
    }

    /// Bodies kept on disk whose files were found missing after the window showed
    /// (`store::check_parts`, #519) read from then on as an opening that looked for them at once
    /// has them: the text says it is unavailable, and nothing asks for them again. Returns how
    /// many messages were marked.
    pub fn mark_unavailable(&mut self, missing: &[ContentRef]) -> usize {
        let missing: HashSet<ContentRef> = missing.iter().copied().collect();
        if missing.is_empty() {
            return 0;
        }
        let gone = |r: Option<ContentRef>| r.is_some_and(|r| missing.contains(&r));
        let marked: Vec<Id> = self
            .mailbox
            .messages
            .iter()
            .filter(|(_, m)| {
                m.kept.as_deref().is_some_and(|k| !k.failed && ((gone(k.text) && m.body.text.is_empty()) || (gone(k.html) && m.body.html.is_none())))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &marked {
            let Some(m) = self.mailbox.messages.get(id) else { continue };
            let mut copy = Message::clone(m);
            if let Some(kept) = copy.kept.as_deref_mut() {
                kept.failed = true;
                if gone(kept.hidden) {
                    kept.hidden = None;
                }
                if gone(kept.text) && copy.body.text.is_empty() {
                    copy.body.text = crate::store_placeholder().to_string();
                }
                kept.text_hash = mailcraft_model::text_hash(&copy.body.text);
            }
            self.put_message(*id, copy);
        }
        // What the sender hid that is gone is no hidden text, and nothing more: the body is read
        // as it always was.
        let hidden_gone: Vec<Id> = self
            .mailbox
            .messages
            .iter()
            .filter(|(id, m)| !marked.contains(id) && m.kept.as_deref().is_some_and(|k| gone(k.hidden)))
            .map(|(id, _)| *id)
            .collect();
        for id in &hidden_gone {
            let Some(m) = self.mailbox.messages.get(id) else { continue };
            let mut copy = Message::clone(m);
            if let Some(kept) = copy.kept.as_deref_mut() {
                kept.hidden = None;
            }
            if copy.kept.as_deref().is_some_and(mailcraft_model::KeptBody::is_empty) {
                copy.kept = None;
            }
            self.put_message(*id, copy);
        }
        if !marked.is_empty() || !hidden_gone.is_empty() {
            self.loads += 1;
        }
        // An original (#30) named among them is asked for again, from its server or from the
        // copy it is being moved out of, and stays named: asking takes nothing away, so content
        // of the same bytes found unreadable is reason enough.
        let originals: Vec<Id> = self
            .mailbox
            .messages
            .iter()
            .filter(|(_, m)| m.original.as_ref().is_some_and(|o| o.data.is_empty() && gone(o.kept)))
            .map(|(id, _)| *id)
            .collect();
        let mut asked = false;
        for id in originals {
            asked |= self.ask_original(id);
        }
        if asked {
            self.rev += 1;
            self.dirty = true;
        }
        marked.len()
    }

    /// The messages whose text, HTML or a file is surely `gone` from the content folder (#3100,
    /// `store::check_parts`) are fetched whole again where a server still has them
    /// ([`crate::cmd::mail::check_again::content_lost`]); the rest stay unavailable. A draft that
    /// was asked for before and can be read again isn't any more ([`Session::words_back`]). Outside
    /// the history: nothing the owner did. Returns how many were asked for again.
    pub fn ask_for_lost_content(&mut self, gone: &[ContentRef]) -> usize {
        self.words_back(None);
        let gone: HashSet<ContentRef> = gone.iter().copied().collect();
        if gone.is_empty() {
            return 0;
        }
        let names = |r: Option<ContentRef>| r.is_some_and(|r| gone.contains(&r));
        let lost: Vec<Id> = self
            .mailbox
            .messages
            .iter()
            .filter(|(_, m)| m.kept.as_deref().is_some_and(|k| names(k.text) || names(k.html)) || m.attachments.iter().any(|a| names(a.kept)))
            .map(|(id, _)| *id)
            .collect();
        let mut asked = 0;
        for id in lost {
            let Some(m) = self.mailbox.message(id) else { continue };
            let kind = self.mailbox.account(m.account).map(|a| a.kind);
            let mut copy = Message::clone(m);
            if crate::cmd::mail::check_again::content_lost(kind, &mut copy, |r| gone.contains(r)) {
                self.put_message(id, copy);
                asked += 1;
            }
        }
        if asked > 0 {
            // What it says of the message is saved, and what was worked out from it is due again.
            self.rev += 1;
            self.dirty = true;
        }
        asked
    }

    /// The drafts (of `account`, or of all) that wait for their server's words, their own being gone
    /// ([`crate::cmd::mail::check_again::wants_words`]), are looked at once more, before an answer is
    /// taken in and once the mailbox is open: one whose own text or HTML can be read after all (the
    /// folder is there again, a virus scanner gave the file back) keeps it, and waits for nothing. It
    /// is in memory then, so that the next save writes it should its file go again. Outside the
    /// history. Returns how many there were.
    pub(crate) fn words_back(&mut self, account: Option<Id>) -> usize {
        use crate::cmd::mail::check_again::{no_words_come, wants_words, words_here};
        let waits = |m: &Message| account.is_none_or(|a| a == m.account) && wants_words(m);
        let waiting: Vec<Id> = self.mailbox.messages.iter().filter(|(_, m)| waits(m)).map(|(id, _)| *id).collect();
        let mut back = 0;
        for id in waiting {
            let Some(m) = self.mailbox.message(id) else { continue };
            let mut copy = Message::clone(m);
            self.read_words(&mut copy);
            if !words_here(&copy) {
                continue;
            }
            no_words_come(&mut copy);
            let brought = in_memory(&copy).saturating_sub(in_memory(m));
            log::info!("message {id}: its text can be read again; its server's isn't taken");
            self.put_message(id, copy);
            self.display_failed.remove(&id);
            self.loads += 1;
            self.used(id, brought);
            back += 1;
        }
        if back > 0 {
            self.rev += 1;
            self.dirty = true;
        }
        back
    }

    /// Bring the text and HTML of `m` into it as far as they can be read now, whether or not they
    /// could be before. What can't be stays named.
    fn read_words(&self, m: &mut Message) {
        let Some(mut kept) = m.kept.as_deref().copied() else { return };
        let read = |r: Option<ContentRef>| r.and_then(|r| self.fetch(&r).ok()).map(|bytes| text_of(&bytes));
        if (m.body.text.is_empty() || m.body.text == crate::store_placeholder())
            && let Some(text) = read(kept.text)
        {
            (m.body.text, kept.text) = (text, None);
        }
        if m.body.html.is_none()
            && let Some(html) = read(kept.html)
        {
            (m.body.html, kept.html) = (Some(html), None);
        }
        if m.hidden_text.is_empty()
            && let Some(hidden) = read(kept.hidden)
        {
            (m.hidden_text, kept.hidden) = (hidden, None);
        }
        kept.failed = kept.text.is_some() || kept.html.is_some();
        if kept.text.is_some() && m.body.text.is_empty() {
            m.body.text = crate::store_placeholder().to_string();
        }
        kept.text_hash = mailcraft_model::text_hash(&m.body.text);
        m.kept = (!kept.is_empty()).then(|| Box::new(kept));
    }

    /// Message `id`, which the owner opened, is fetched whole again when its text, HTML or a file is
    /// gone from the content folder, or went with the folder (#3255,
    /// [`crate::io::ContentSource::gone_with_folder`]), and a server still has it
    /// ([`crate::cmd::mail::check_again::content_lost`]). That one alone: a folder that is not there
    /// asks for nothing until a message is opened. Whether it was asked for.
    pub(crate) fn ask_for_opened(&mut self, id: Id) -> bool {
        let Some(m) = self.mailbox.message(id).filter(|m| !m.unfetched) else { return false };
        let kind = self.mailbox.account(m.account).map(|a| a.kind);
        if kind == Some(mailcraft_model::AccountKind::Local) {
            return false;
        }
        let kept = m.kept.as_deref();
        let noted = kept.is_some_and(|k| k.failed);
        let text = kept.and_then(|k| k.text).filter(|_| noted || m.body.text.is_empty());
        let html = kept.and_then(|k| k.html).filter(|_| m.body.html.is_none());
        let files = m.attachments.iter().filter(|a| !a.is_loaded()).filter_map(|a| a.kept);
        let Ok((path, source)) = self.content_origin() else { return false };
        // (So many are looked for: a message with more is asked for by one of these.)
        if !text.into_iter().chain(html).chain(files).take(MOST_LOOKED_FOR).any(|r| source.gone_with_folder(path, &r)) {
            return false;
        }
        let mut copy = Message::clone(m);
        if !crate::cmd::mail::check_again::content_lost(kind, &mut copy, |r| source.gone_with_folder(path, r)) {
            return false;
        }
        self.put_message(id, copy);
        // What it says of the message is saved, and what was worked out from it is due again.
        self.rev += 1;
        self.dirty = true;
        true
    }

    /// Put `m`, message `id` with more or less of its content in memory, in the place of the
    /// one the mailbox has. The one it replaces may still be held by an Undo or Redo step: the
    /// content it keeps on disk is kept from the sweep while it is (`store::keep_held`). In a command,
    /// the state the command started from gets it too ([`Session::run`]).
    fn put_message(&mut self, id: Id, m: Message) {
        self.put_in_place(id, m, false);
    }

    /// [`Session::put_message`]; `in_steps`: `m` is the message with content let go of, and the
    /// Undo and Redo steps let go of it too ([`Session::lean_steps`]).
    fn put_in_place(&mut self, id: Id, m: Message, in_steps: bool) {
        let new = Arc::new(m);
        let Some(old) = self.mailbox.messages.insert(id, new.clone()) else { return };
        #[cfg(not(target_arch = "wasm32"))]
        if in_steps {
            self.lean_steps(id, &old);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = in_steps;
        if Arc::strong_count(&old) > 1 {
            self.hold(std::iter::once(&old));
        }
        if let Some(swaps) = &mut self.swaps {
            swaps.push(Swap { id, old, new });
        }
    }

    /// The budget let go of message `id`'s content. Undo and Redo steps let go of it too, including
    /// versions from before a flag or a move, wherever the same content is on disk.
    #[cfg(not(target_arch = "wasm32"))]
    fn lean_steps(&mut self, id: Id, old: &Arc<Message>) {
        let Some(path) = self.path.clone() else { return };
        let kept = std::cell::OnceCell::new();
        let kept = || kept.get_or_init(|| crate::store::KeptNow::of(&path)).as_ref();
        self.revise_step_messages(id, old, |m| if in_memory(m) == 0 { None } else { crate::store::evictable(kept()?, id, m) });
    }

    /// Carry a change to the storage or classification of content into Undo and Redo without
    /// changing what the owner did. Steps that held `old` get the new live message. Each other
    /// version is revised once and its new copy is held from sweeping. Shared chunks stay shared.
    fn revise_step_messages(&mut self, id: Id, old: &Arc<Message>, mut revise: impl FnMut(&Message) -> Option<Message>) {
        if self.history.is_empty() && self.redo.is_empty() {
            return;
        }
        let Some(new) = self.mailbox.messages.get(&id) else { return };
        let mut done = mailcraft_model::messages::Replaced::default();
        // Each version found in a step, before and after this change.
        let mut made: Vec<(Arc<Message>, Arc<Message>)> = vec![(old.clone(), new.clone())];
        let live = &self.mailbox.messages;
        let mut revised = |theirs: &Arc<Message>| -> Arc<Message> {
            if let Some((_, updated)) = made.iter().find(|(was, _)| Arc::ptr_eq(was, theirs)) {
                return updated.clone();
            }
            let updated = revise(theirs).map_or_else(|| theirs.clone(), Arc::new);
            made.push((theirs.clone(), updated.clone()));
            updated
        };
        for step in self.history.iter_mut().chain(self.redo.iter_mut()) {
            if let Some(theirs) = step.mailbox.messages.get(&id).cloned() {
                let updated = revised(&theirs);
                if !Arc::ptr_eq(&updated, &theirs) {
                    step.mailbox.messages.put_in_place_of(id, &theirs, &updated, live, &mut done);
                }
            }
            // What a step noted of a Microsoft, EWS or JMAP account's message, as it was right
            // after the step, holds its content too.
            if let Some(theirs) = step.touched.message_mut(id) {
                *theirs = revised(theirs);
            }
        }
        self.hold(made.iter().skip(1).filter(|(was, updated)| !Arc::ptr_eq(was, updated)).map(|(_, updated)| updated));
    }

    /// Mail set aside with a folder its server no longer lists
    /// ([`Mailbox::gone_with_folders`](mailcraft_model::Mailbox::gone_with_folders)) is in no
    /// mailbox file while it waits to be seen in another folder. Set aside, it is the message the
    /// save that dropped its record keeps from the sweep; one a command changed while it waits
    /// (a category renamed) is another, and what it keeps on disk (its content, its header block)
    /// is kept here: every one set aside or changed since `before` (#2400). Held weakly: once it
    /// is let go of, so is its content.
    pub(crate) fn hold_set_aside(&self, before: &BTreeMap<(Id, String), Arc<Message>>) {
        let parked = &self.mailbox.gone_with_folders;
        if parked.is_empty() {
            return;
        }
        self.hold(parked.iter().filter(|(key, m)| before.get(*key).is_none_or(|was| !Arc::ptr_eq(was, m))).map(|(_, m)| m));
    }

    /// Mail set aside with a folder (`before`, as [`Session::hold_set_aside`] takes it) that a
    /// listing has since seen in another folder is back in the mailbox as a new copy, which no
    /// saved file names yet and which a hold on the copy set aside no longer covers: what it keeps
    /// on disk is kept from every sweep until a save names it (#2400).
    pub(crate) fn protect_restored(&self, before: &BTreeMap<(Id, String), Arc<Message>>) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = &self.path {
            let parked = &self.mailbox.gone_with_folders;
            for (_, was) in before.iter().filter(|(key, _)| !parked.contains_key(*key)) {
                if let Some(m) = self.mailbox.messages.get(&was.id) {
                    crate::store::protect_kept(path, m);
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = before;
    }

    /// Keep what `messages` keep on disk from the sweep while something holds them.
    fn hold<'a>(&self, messages: impl IntoIterator<Item = &'a Arc<Message>>) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = &self.path {
            crate::store::keep_held(path, messages);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = messages;
    }

    /// After a command changed the mailbox: the messages of the state before it (its Undo step)
    /// that the mailbox no longer has as they were (`changes`, as they were and are now), kept
    /// from the sweep while that step holds them.
    fn hold_replaced(&self, changes: &[(Id, Option<Arc<Message>>, Option<Arc<Message>>)]) {
        self.hold(changes.iter().filter_map(|(_, was, _)| was.as_ref()));
    }

    /// Message `id` was just used, with `brought` more bytes in memory: it goes to the back of
    /// the line, and what is past the budget at the front goes back to disk.
    fn used(&mut self, id: Id, brought: u64) {
        let mut bytes = brought;
        if let Some(at) = self.resident.iter().position(|(r, _)| *r == id)
            && let Some((_, before)) = self.resident.remove(at)
        {
            bytes = bytes.saturating_add(before);
        }
        if bytes == 0 {
            return;
        }
        self.resident.push_back((id, bytes));
        self.resident_bytes = self.resident_bytes.saturating_add(brought);
        self.evict(id);
    }

    /// Messages `ids` were just taken in whole from their server (a download, #2616): what each
    /// now holds in memory that a save keeps outside the mailbox file counts against
    /// [`Session::loaded_budget`] as content brought in from disk does, in place of what was
    /// counted for it before. Once a save has written them, what is past the budget goes back to
    /// naming it on disk at the next one taken in or brought in, so that a long download holds
    /// about the budget and the batch just taken, not everything it brought.
    pub(crate) fn took_whole(&mut self, ids: &[Id]) {
        self.forget_signatures(ids);
        #[cfg(not(target_arch = "wasm32"))]
        {
            // One look over the line for its highest id: a message past it (just made, as most of a
            // download is) isn't in the line, and isn't looked for there.
            let mut top = self.resident.iter().map(|(r, _)| *r).max().unwrap_or(0);
            for id in ids {
                if *id <= top
                    && let Some(at) = self.resident.iter().position(|(r, _)| r == id)
                    && let Some((_, was)) = self.resident.remove(at)
                {
                    self.resident_bytes = self.resident_bytes.saturating_sub(was);
                }
                let now = self.mailbox.messages.get(id).filter(|m| may_go(m)).map_or(0, |m| in_memory(m));
                // Out of the line already: to its back without `used`'s second look for it.
                if now > 0 {
                    top = top.max(*id);
                    self.resident.push_back((*id, now));
                    self.resident_bytes = self.resident_bytes.saturating_add(now);
                    self.evict(*id);
                }
            }
        }
    }

    /// Let go of content brought into messages, the longest unused first, until what is kept is
    /// within [`Session::loaded_budget`]. Only what the mailbox file names as it is, and so is
    /// on disk, goes (`store::evictable`); a message shown or picked (or `keep`) stays, and so
    /// does one that can't go yet (changed since the last save, or the file busy being written):
    /// it keeps its place in the line and is tried again at a later load. A few tries a load.
    fn evict(&mut self, keep: Id) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(path) = self.path.clone() else { return };
            if self.resident_bytes <= self.loaded_budget {
                return;
            }
            // The counts' map of messages would hold what goes here in memory (#2594): it goes
            // now, the counts first brought in step with the mailbox as it is (it can have changed
            // under the same revision, #3025 review), and the mailbox's is taken again after, as
            // letting go changes nothing they count.
            let seen = self.counts_seen.take();
            let counted = self.counts_caught_up(seen);
            let kept = crate::store::KeptNow::of(&path);
            let mut tries = self.resident.len().min(EVICT_TRIES);
            while self.resident_bytes > self.loaded_budget && tries > 0 {
                tries -= 1;
                let Some((id, bytes)) = self.resident.pop_front() else { break };
                let Some(m) = self.mailbox.messages.get(&id) else {
                    // Gone from the mailbox: nothing of it is kept here any more.
                    self.resident_bytes = self.resident_bytes.saturating_sub(bytes);
                    continue;
                };
                let lean = if id == keep || self.sel.messages.contains(&id) {
                    None
                } else {
                    kept.as_ref().and_then(|kept| crate::store::evictable(kept, id, m))
                };
                // A search under way has what it is looking for matched first: its body is
                // about to be named only, and the list reads it after this.
                // Within what is left of its budget: one it can't say of is left to the list,
                // which counts it as not searched.
                let mut budget = mailcraft_model::shown::ShownBudget::of(self.search_work_left);
                let hit = lean.as_ref().and(self.search_pass.as_ref()).and_then(|(q, _)| {
                    q.matches_within(m, |at| self.offset_at(at), |_| None, |need| mailcraft_model::search::Read::within(m, need, &mut budget))
                });
                self.search_work_left = budget.work;
                if let (Some(hit), Some((_, hits))) = (hit, &mut self.search_pass) {
                    hits.insert(id, hit);
                }
                match lean {
                    Some(lean) => {
                        // What a save hasn't written yet (a file changed since) stays: it keeps
                        // its count and its place, to go at a later try.
                        let left = if may_go(&lean) { in_memory(&lean).min(bytes) } else { 0 };
                        self.put_in_place(id, lean, true);
                        self.resident_bytes = self.resident_bytes.saturating_sub(bytes.saturating_sub(left));
                        if left > 0 {
                            self.resident.push_back((id, left));
                        }
                        self.loads += 1;
                    }
                    None => self.resident.push_back((id, bytes)),
                }
            }
            if counted {
                self.counts_seen_again();
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = keep;
    }

    /// Messages `ids` have no content in memory any more (they went back to their headers and
    /// preview, #143): what was counted for them is let go of.
    pub(crate) fn let_go(&mut self, ids: &std::collections::HashSet<Id>) {
        let mut freed = 0u64;
        self.resident.retain(|(id, bytes)| {
            let goes = ids.contains(id);
            if goes {
                freed = freed.saturating_add(*bytes);
            }
            !goes
        });
        self.resident_bytes = self.resident_bytes.saturating_sub(freed);
    }

    /// Let go of the content brought into messages, from the message after `from` (from the
    /// first: `None`) on, as the budget does ([`Session::evict`]): a message whose body or files
    /// are in memory and safely on disk as they are goes back to naming them, and its Undo and
    /// Redo steps let go of them too. The messages `keep` names (open in a window, being written)
    /// and those selected stay as they are. For a window out of sight a while; what is shown
    /// again is read again. At most `most` messages are looked at in one call, whether they could
    /// go or not: the answer is the message to go on
    /// after, `None` once every message was looked at. Nothing is let go of while a command or a
    /// search runs.
    pub fn let_go_of_content(&mut self, from: Option<Id>, keep: &HashSet<Id>, most: usize) -> Option<Id> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.swaps.is_some() || self.search_pass.is_some() {
                return from;
            }
            let path = self.path.clone()?;
            // As the budget's eviction does: the counts' map of messages lets go too (#2594).
            let seen = self.counts_seen.take();
            let counted = self.counts_caught_up(seen);
            let mut next = from.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
            let mut left = most.max(1);
            let mut stopped = None;
            let kept = crate::store::KeptNow::of(&path);
            loop {
                let found = self
                    .mailbox
                    .messages
                    .range((next, std::ops::Bound::Unbounded))
                    // What is selected stays, as the budget's own eviction leaves it.
                    .find(|(id, m)| !keep.contains(id) && !self.sel.messages.contains(id) && may_go(m))
                    .map(|(id, m)| (*id, kept.as_ref().and_then(|kept| crate::store::evictable(kept, *id, m))));
                let Some((id, lean)) = found else { break };
                next = std::ops::Bound::Excluded(id);
                if let Some(lean) = lean {
                    self.put_in_place(id, lean, true);
                    self.loads += 1;
                }
                // Each one looked at counts, let go of or not: a slice is never a walk of all.
                left -= 1;
                if left == 0 {
                    stopped = Some(id);
                    break;
                }
            }
            if counted {
                self.counts_seen_again();
            }
            if stopped.is_some() {
                return stopped;
            }
            // What is counted as brought in is what of it is still in memory and could go.
            let messages = &self.mailbox.messages;
            self.resident.retain_mut(|(id, bytes)| {
                let now = messages.get(id).filter(|m| may_go(m)).map_or(0, |m| in_memory(m));
                *bytes = (*bytes).min(now);
                *bytes > 0
            });
            self.resident_bytes = self.resident.iter().map(|(_, b)| *b).fold(0, u64::saturating_add);
            None
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (from, keep, most);
            None
        }
    }

    /// The mailbox was `was` and is now another (an undo or a redo): what is counted as brought
    /// into a message that holds less of it now (its body named on disk again, #688) is let go
    /// of by as much, so that the count is never more than what is held.
    fn recount(&mut self, was: &Mailbox) {
        let mut freed = 0u64;
        for (id, bytes) in &mut self.resident {
            let (Some(then), Some(now)) = (was.messages.get(id), self.mailbox.messages.get(id)) else { continue };
            if Arc::ptr_eq(then, now) {
                continue;
            }
            let less = in_memory(then).saturating_sub(in_memory(now)).min(*bytes);
            *bytes = bytes.saturating_sub(less);
            freed = freed.saturating_add(less);
        }
        self.resident.retain(|(_, bytes)| *bytes > 0);
        self.resident_bytes = self.resident_bytes.saturating_sub(freed);
    }

    /// How many bytes brought into messages this session keeps there now.
    pub fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }

    /// Bring in what showing message `id` needs: its body, the pictures its HTML shows in place
    /// (`cid:`), and any calendar part (an invitation's bar reads it). Other attachments wait
    /// until they are opened or saved. What fails is said once: the message isn't asked for again
    /// ([`Session::needs_load_for_display`]) until the mailbox is opened anew.
    pub fn load_for_display(&mut self, id: Id) -> Result<bool, CmdError> {
        let loaded = self.load_for_display_once(id);
        if loaded.is_err() {
            self.display_failed.insert(id);
        }
        loaded
    }

    fn load_for_display_once(&mut self, id: Id) -> Result<bool, CmdError> {
        // The body first: which pictures are shown is in its HTML.
        let body = self.load_where(id, |_| false)?;
        let Some(m) = self.mailbox.message(id) else { return Ok(body) };
        let ids = shown_ids(m.body.html.as_deref().unwrap_or(""));
        let parts = self.load_where(id, move |a| is_readable_calendar_part(a) || shown_in(&ids, a))?;
        Ok(body || parts)
    }

    /// Whether showing message `id` would bring anything into memory ([`Session::load_for_display`]).
    pub fn needs_load_for_display(&self, id: Id) -> bool {
        let Some(m) = self.mailbox.message(id).filter(|_| !self.display_failed.contains(&id)) else { return false };
        if m.body_is_kept() {
            return true;
        }
        // (Asked every frame of the message shown: its HTML is read only for a part not in memory
        // that it may ask for, one with a Content-ID.)
        let mut ids = None;
        m.attachments.iter().any(|a| {
            !a.is_loaded()
                && (is_readable_calendar_part(a)
                    || (!a.content_id.is_empty() && shown_in(ids.get_or_insert_with(|| shown_ids(m.body.html.as_deref().unwrap_or(""))), a)))
        })
    }

    /// The whole mailbox with every part in memory, as a self-contained file needs it (File ›
    /// Save As, an export, saving to another place): a copy when anything had to be fetched. An
    /// error names the message whose content couldn't be read.
    pub fn loaded_mailbox(&self) -> Result<Mailbox, CmdError> {
        let mut mailbox = self.mailbox.clone();
        for (id, m) in &self.mailbox.messages {
            let failed = m.kept.as_deref().is_some_and(|k| k.failed);
            if failed || !m.is_loaded() || !m.header_block.is_loaded() {
                mailbox.messages.insert(*id, self.loaded_for_copy(*id)?);
            }
        }
        Ok(mailbox)
    }

    /// The messages of the Outbox `outbox` holds, whole, for a synchronisation to send: a
    /// message whose content can't be read is left out of this run, with a line in the log,
    /// rather than sent without its files.
    pub fn loaded_outbox(&self, outbox: Vec<Message>) -> Vec<Message> {
        outbox
            .into_iter()
            .filter_map(|m| {
                // (A text that couldn't be read says so in its place: in memory, but not the text.)
                if m.is_loaded() && m.header_block.is_loaded() && !m.kept.as_deref().is_some_and(|k| k.failed) && !crate::says_unavailable(&m) {
                    return Some(m);
                }
                match self.loaded_to_send(m.id) {
                    // (With the Outbox message's own slot for what it goes as, so that the Encrypted
                    // message the host makes of this copy reaches it, and Sent Items keeps that,
                    // never the clear text: CodeRabbit on #1116.)
                    Ok(loaded) => Some(Message { sealed: m.sealed.clone(), ..Message::clone(&loaded) }),
                    Err(e) => {
                        log::warn!("message {} stays in the Outbox this time: {e}", m.id);
                        None
                    }
                }
            })
            .collect()
    }

    /// Before the list is built for a search that reads bodies: the bodies it lacks of the
    /// messages the word index didn't answer for (`decided`), newest first, within [`Session::search_time`]; the rest are counted as not searched. Bringing them
    /// in keeps within [`Session::loaded_budget`], so a body may be let go of again before the
    /// list is built: each is matched before it goes, and what is returned says whether it did
    /// (for `list::listing`).
    fn load_bodies_for_search(
        &mut self,
        decided: &std::collections::HashMap<Id, bool>,
        budget: &mut mailcraft_model::shown::ShownBudget<'_>,
    ) -> std::collections::HashMap<Id, bool> {
        self.search_pass = None;
        let query = self.search_query();
        if query.is_empty() || !query.reads_bodies() {
            return Default::default();
        }
        // The messages the list looks at (`list::rows`) that the word index didn't answer for:
        // from the folders' own lists, counted before the search ([`Session::rows`]), or for a
        // search of every mailbox the messages walked in place (#2594).
        let mut wanted: Vec<(Timestamp, Id)> =
            crate::list::messages_in_view(self).filter(|m| m.body_is_kept() && !decided.contains_key(&m.id)).map(|m| (m.date, m.id)).collect();
        if wanted.is_empty() {
            return Default::default();
        }
        wanted.sort_unstable_by(|a, b| b.cmp(a));
        self.search_pass = Some((query, Default::default()));
        // (A body matched as it is let go of again is worked out within the same budget.)
        self.search_work_left = budget.work;
        for (_, id) in wanted {
            if (budget.out_of_time)() {
                break;
            }
            // A body that can't be read says so in its place, and is not asked for again. One not
            // brought in is one the list can't say of (`list::listing`).
            let _ = self.load_where(id, |_| false);
        }
        budget.work = budget.work.min(self.search_work_left);
        // Kept: what is let go of until the list changes is matched before it goes, too.
        self.search_pass.as_ref().map(|(_, hits)| hits.clone()).unwrap_or_default()
    }

    /// What is selected is in the folder in view, or where its search looks (#485), or listed under
    /// its open conversation there (#503): one gone, taken elsewhere by a run, or left in a folder
    /// the view has left, is let go of.
    fn select_in_view(&mut self) {
        let outside: HashSet<Id> = {
            let in_view = crate::list::in_view(self);
            self.sel.messages.iter().copied().filter(|id| !self.mailbox.message(*id).is_some_and(&in_view)).collect()
        };
        if outside.is_empty() {
            return;
        }
        // (Only a message that is here may be listed anywhere.)
        let under: HashSet<Id> = if self.view.open.is_empty() || outside.iter().all(|id| self.mailbox.message(*id).is_none()) {
            HashSet::new()
        } else {
            self.rows().iter().filter(|r| r.under.is_some() && outside.contains(&r.id)).map(|r| r.id).collect()
        };
        self.sel.messages.retain(|id| !outside.contains(id) || under.contains(id));
    }

    /// What Delete and Move take of the selection (#503): each selected message, and for one
    /// selected by its conversation's row, every message that row stands for in the list. A closed
    /// conversation's row is that row whichever way its message came to be selected: it is drawn
    /// selected, and what is drawn is what is taken. Not the conversation's messages in other
    /// folders (a reply in Sent Items): those go only when they are selected themselves, under the
    /// open conversation, as in Outlook. Nothing of a collapsed group's row (#929): that row is
    /// the switch that expands the group, and stands for no message, its own included.
    pub fn acting_on(&mut self) -> Vec<Id> {
        if !self.rows_take_more() {
            return self.sel.messages.clone();
        }
        let rows = self.rows();
        self.acting_on_in(&rows)
    }

    /// Whether a row selected may stand for more messages than its own: a conversation's, or a
    /// collapsed group's (#929); without either the selection is what is taken, and the list
    /// isn't built for it.
    fn rows_take_more(&self) -> bool {
        !self.sel.messages.is_empty() && (self.view.conversations || self.folds_now())
    }

    /// What the list's `rows` draw selected (#503), worked out once for them and the selection, so
    /// that a row drawn asks a set and nothing more ([`Drawn::shows`]).
    pub fn drawn(&self, rows: &[Row]) -> Drawn {
        let messages: HashSet<Id> = self.sel.messages.iter().copied().collect();
        // The messages a conversation's row was picked by, as the conversation.
        let picked: HashSet<Id> = self.sel.whole.iter().copied().filter(|id| messages.contains(id)).collect();
        // (Not a collapsed group's row: it stands for itself alone, #929.)
        let whole = match picked.is_empty() {
            true => HashSet::new(),
            false => rows
                .iter()
                .filter(|r| r.under.is_none() && r.folded.is_none() && r.members.iter().any(|m| picked.contains(m)))
                .map(|r| r.id)
                .collect(),
        };
        // Rows under a conversation are listed only while one is open.
        let taken = match self.view.open.is_empty() {
            true => HashSet::new(),
            false => self.acting_on_in(rows).into_iter().collect(),
        };
        Drawn { messages, whole, taken }
    }

    /// Whether the list's row `row` was picked as the conversation (#503): by one of its messages,
    /// which needn't be the one on top of it now (a newer one came, or another tab lists the
    /// conversation with another message on top).
    pub fn picked_whole(&self, row: &Row) -> bool {
        // (Never a collapsed group's row: it stands for itself alone, #929.)
        if row.folded.is_some() {
            return false;
        }
        row.under.is_none() && self.sel.whole.iter().any(|id| row.members.contains(id) && self.sel.messages.contains(id))
    }

    /// Whether the list in view shows any group collapsed (#929), which is what makes a row able
    /// to be a group's: the groups have to be on, the arrangement has to be one that folds, there
    /// has to be no search, and the folder has to have something kept. Asked before any of the
    /// work that looks for a folded row, so that a folder with nothing collapsed, a search, or a
    /// list arranged by categories costs nothing.
    pub(crate) fn folds_now(&self) -> bool {
        self.groups_collapse() && self.prefs.collapsed_in(self.view.folder).next().is_some()
    }

    /// Whether the groups of the list in view collapse at all (#929): with the groups turned off
    /// there are no headings, arranged by categories a message is listed under each of its
    /// categories, and while something is searched for every group shows whole. The window asks
    /// this before it makes a heading a switch, so that a heading never takes a click the engine
    /// would refuse.
    pub fn groups_collapse(&self) -> bool {
        self.prefs.show_groups && self.view.sort != crate::SortBy::Categories && mailcraft_model::search::Query::parse(&self.view.search).is_empty()
    }

    /// The groups kept collapsed have changed, so the list is built again at once (#929).
    ///
    /// The list is keyed on the groups collapsed in the folder in view ([`Session::list_state`]),
    /// so the rows from before are answered as another list's by themselves. Built here, and not
    /// left to whoever asks next, because what reads the rows without building them
    /// ([`Session::focus_on_collapsed_group`], and [`Session::reading`] through it) answers "a
    /// collapsed group's row" while they can't be read: a command that collapses or expands and
    /// then asks would get that answer about a list that no longer exists, and the message it just
    /// brought into sight would count as hidden. Every way to the kept groups ends here, so the
    /// rule holds itself instead of asking each caller to remember it.
    ///
    /// The mailbox's own revision is left alone. Nothing of the mailbox changed, and the work kept
    /// by it (the folders' counts, the thread index, the senders' warnings) would be thrown away
    /// for a fold.
    pub(crate) fn groups_changed(&mut self) {
        let _ = self.rows();
    }

    /// A selected message that sits inside a collapsed group brings that group into sight again
    /// (#929): opened from an alert, a task, an import, Undo, a search that ended or the reading
    /// pane's conversation list, it is the message that was asked for, and no collapsed group
    /// hides what is selected. Picked in the list itself, a group's own row is the switch that
    /// expands it, so it expands nothing; asked for from `elsewhere`, that row's message is a
    /// message like any other.
    pub(crate) fn expand_for_selected(&mut self, elsewhere: bool) {
        let folder = self.view.folder;
        // (Asked on every way into the list, so it costs nothing where there is nothing to do.)
        if self.sel.messages.is_empty() || self.prefs.collapsed_in(folder).next().is_none() {
            return;
        }
        let selected: HashSet<Id> = self.sel.messages.iter().copied().collect();
        let groups: Vec<String> = self
            .rows()
            .iter()
            .filter(|r| {
                r.under.is_none()
                    && r.folded.is_some()
                    && r.members.iter().chain(r.others.iter()).any(|m| (elsewhere || *m != r.id) && selected.contains(m))
            })
            .filter_map(|r| r.group_key.clone())
            .collect();
        if groups.is_empty() {
            return;
        }
        for key in &groups {
            self.prefs.expand_group(folder, key);
        }
        self.groups_changed();
    }

    /// What the collapsed groups of `rows` hide of the selection, with the row that hides each
    /// (#929): the groups' own rows among them, which stand for no message either.
    ///
    /// Only what is selected, never a group's whole membership: a group holds every message of its
    /// days, and collecting them all would be a set the size of the folder for the answer
    /// "nothing", which is the usual one.
    ///
    /// Asked by the readers of the selection and not only by [`Session::drop_folded_selection`],
    /// which `normalize` runs after every command, because a fold comes over a selection with no
    /// command running at all: at midnight Today becomes Yesterday, the list is built again for
    /// the new day, and what was selected in Today is inside a collapsed Yesterday. The next
    /// command would act on it before `normalize` ever looked.
    pub(crate) fn hidden_of_selection(&self, rows: &[Row]) -> HashMap<Id, Id> {
        if self.sel.messages.is_empty() {
            return HashMap::new();
        }
        let selected: HashSet<Id> = self.sel.messages.iter().copied().collect();
        rows.iter()
            .filter(|r| r.under.is_none() && r.folded.is_some())
            .flat_map(|r| r.members.iter().chain(r.others.iter()).filter(|m| selected.contains(m)).map(|m| (*m, r.id)))
            .collect()
    }

    /// [`Session::hidden_of_selection`], as the set of what is hidden.
    pub(crate) fn hidden_in(&self, rows: &[Row]) -> HashSet<Id> {
        self.hidden_of_selection(rows).into_keys().collect()
    }

    /// Whether the selection ends on a collapsed group's row of the message list (#929). Such a
    /// row is the switch that expands the group again and stands for no message, its own
    /// included: no command acts on it ([`Session::acting_on`]), and the reading pane shows none.
    /// Where the rows the list was built from can't be read, the answer is yes, because the one
    /// that refuses a command is safer than the one that hands it a message out of sight
    /// ([`Session::groups_changed`] is what keeps them current).
    pub(crate) fn focus_on_collapsed_group(&self) -> bool {
        let Some(id) = self.sel.focus() else { return false };
        if !self.folds_now() {
            return false;
        }
        match self.rows_in_view() {
            // On a row of the list: a collapsed group's row stands for no message, any other row
            // stands for its own. On no row at all: a fold may have come over the focus with no
            // command running (midnight), so the folded rows are asked whether they hold it. That
            // walk is the slow one, and this is the only way to it: a message the list shows is
            // one of its rows.
            Some(rows) if rows.iter().any(|r| r.id == id) => rows.iter().any(|r| r.id == id && r.under.is_none() && r.folded.is_some()),
            Some(rows) => rows.iter().any(|r| r.under.is_none() && r.folded.is_some() && (r.members.contains(&id) || r.others.contains(&id))),
            // The rows the list was built from can't be read here (the day rolled over, the word
            // index finished, a zone changed), and a group is collapsed: whether the focus is on
            // its row is unknown. The answer that refuses a command is the one to give, because
            // the other hands a command a message that may be out of sight.
            None => true,
        }
    }

    /// Whether what is selected is one collapsed group's row and nothing else (#929).
    pub fn on_collapsed_group(&self) -> bool {
        self.sel.messages.len() == 1 && self.focus_on_collapsed_group()
    }

    /// The message the selection ends on, as the reading pane shows it and as Reply, Forward and
    /// the rest take it: nothing while that row is a collapsed group's (#929), which is the
    /// switch that expands the group and stands for no message.
    ///
    /// This reads the rows the list was last built from rather than building them, and answers
    /// nothing where they can't be read while a group is collapsed
    /// ([`Session::focus_on_collapsed_group`]).
    pub fn reading(&self) -> Option<Id> {
        self.sel.focus().filter(|_| !self.focus_on_collapsed_group())
    }

    /// The message [`Session::reading`] picks, for the commands that work on the one message the
    /// owner is reading (#929): nothing while a collapsed group's row is what is selected.
    pub fn reading_message(&self) -> Option<&Message> {
        self.reading().and_then(|id| self.mailbox.message(id))
    }

    /// [`Session::acting_on`], with the list's `rows`: also for a caller that can't fill the list's
    /// cache, such as the question put to the owner about a Delete.
    pub fn acting_on_in(&self, rows: &[Row]) -> Vec<Id> {
        let whole: HashSet<Id> = self.sel.whole.iter().copied().collect();
        let hidden = self.hidden_in(rows);
        // The row each selected message is on top of, and the row of a message it was picked as
        // the conversation by, which another may be on top of now (looked for only then).
        let tops = rows.iter().filter(|r| r.under.is_none());
        let mut rows_of: HashMap<Id, &Row> = tops.clone().map(|r| (r.id, r)).collect();
        if whole.iter().any(|id| !rows_of.contains_key(id)) {
            // (Not a collapsed group's row: a conversation picked in it isn't the group, #929.)
            for r in tops.filter(|r| r.conversation() && r.folded.is_none()) {
                for m in r.members.iter().filter(|m| whole.contains(m)) {
                    rows_of.entry(*m).or_insert(r);
                }
            }
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for id in &self.sel.messages {
            // A collapsed group's row (#929) is the switch that expands the group, and stands for
            // no message, its own included: nothing of it is acted on while the group is
            // collapsed, and nothing the group hides either.
            if hidden.contains(id) || rows_of.get(id).is_some_and(|r| r.folded.is_some()) {
                continue;
            }
            let members = rows_of.get(id).filter(|r| r.conversation() && (whole.contains(id) || (!r.open && r.id == *id)));
            for x in members.map_or_else(|| std::slice::from_ref(id), |r| r.members.as_slice()) {
                if seen.insert(*x) {
                    out.push(*x);
                }
            }
        }
        out
    }

    /// Keep the view and the selection pointing at things that exist.
    pub fn normalize(&mut self) {
        // The Folders view is Mail's: whatever command left Mail (View › Day, Go to Date, a
        // reminder's Open…) leaves it too (#2727).
        if self.view.module != Module::Mail {
            self.view.folder_list = false;
        }
        if self.mailbox.folder(self.view.folder).is_none() {
            self.view.folder = self.mailbox.inbox().unwrap_or(0);
        }
        // The calendar's times are by the clock of the zone it is shown in. First, because moving
        // them makes the message list due again, and everything below reads the rows.
        self.settle_zone();
        // What a collapsed group hides leaves the selection (#929) before `select_in_view` does
        // its own work: a message of another folder, listed under an open conversation, is let go
        // of there, and the group's row would then have nothing to take the focus from.
        self.drop_folded_selection();
        self.select_in_view();
        let mb = &self.mailbox;
        self.sel.messages.dedup();
        // A kept message is kept only in the list it was selected in, while it is selected (#428).
        let list = self.list_of();
        Stays::follow(&mut self.sel.stays, &self.sel.messages, &list);
        if self.sel.contact.is_some_and(|c| mb.contact(c).is_none()) {
            self.sel.contact = None;
        }
        if self.sel.event.is_some_and(|e| mb.event(e).is_none()) {
            self.sel.event = None;
            self.sel.event_day = None;
        }
        if self.sel.task.is_some_and(|t| mb.task(t).is_none()) {
            self.sel.task = None;
        }
        // A flagged message stays selected in the To-Do List while the list has a row for it
        // (#2369): one moved to Deleted Items and back, or marked complete under Active and
        // flagged again, isn't selected again by itself. (Undo brings the selection back with
        // the message.)
        if self.sel.todo_message.is_some_and(|m| !crate::cmd::todo::shows_message(self, m)) {
            self.sel.todo_message = None;
        }
        let fallback = mb.default_account().map_or(0, |a| a.id);
        let gone = |c: &Compose| mb.account(c.account).is_none();
        if self.compose.iter().chain(&self.composing).any(gone) {
            let always = crate::cmd::compose::always_cc_of(self, fallback);
            for c in self.compose.iter_mut().chain(self.composing.iter_mut()).filter(|c| gone(c)) {
                c.account = fallback;
                crate::cmd::compose::swap_always_cc(c, &always);
            }
        }
        // And its times are by the clock of the zone the calendar is shown in.
        self.settle_zone();
        self.normalize_calendar_selection();
    }

    /// Keep instance selection and legacy focus coherent after a command or a server sweep.
    ///
    /// Every successful command comes here. When neither the mailbox ([`Session::rev`]) nor the
    /// calendar selection has changed since it was last put right, it is right as it is; else
    /// each series is looked at once for all of its selected days (`cmd::calendar::days_gone`).
    fn normalize_calendar_selection(&mut self) {
        if self.sel.events.is_empty() {
            return;
        }
        if self.calendar_settled.as_ref().is_some_and(|(rev, focus)| *rev == self.rev && focus.is(&self.sel)) {
            return;
        }
        self.settle_calendar_selection();
        self.calendar_settled = Some((self.rev, CalendarFocus::of(&self.sel)));
    }

    fn settle_calendar_selection(&mut self) {
        let here = crate::cmd::remote::offset_of(self);
        let mailbox = &self.mailbox;
        let selection = &mut self.sel;
        // A legacy producer focused something else: its single target replaces the old set.
        let replaced = selection.events.last().and_then(|item| {
            let event = mailbox.event(item.id)?;
            let date = item.day.filter(|_| event.recurrence.is_some()).map_or(event.start.date, |day| event.occurrence_times(day, &here).0.date);
            // (Another day beside the same one-off appointment names nothing else of it: a server
            // that moved it moved the focus with it, and its date is put right below. Of a series,
            // another day is another occurrence.)
            let elsewhere = event.recurrence.is_some() && selection.event_day.is_some_and(|day| day != date);
            Some(selection.event.is_some() && (selection.event != Some(item.id) || elsewhere))
        });
        if replaced == Some(true) {
            selection.events.clear();
            return;
        }
        selection.events.truncate(MAX_SELECTED_EVENTS);
        // The days each selected series no longer has, read once per series.
        let mut days_of: Vec<(Id, Vec<Date>)> = Vec::new();
        for item in &selection.events {
            if let Some(day) = item.day {
                match days_of.iter_mut().find(|(id, _)| *id == item.id) {
                    Some((_, days)) => days.push(day),
                    None => days_of.push((item.id, vec![day])),
                }
            }
        }
        let gone: Vec<(Id, HashSet<Date>)> = days_of
            .iter()
            .filter_map(|(id, days)| {
                let event = mailbox.event(*id).filter(|event| event.recurrence.is_some())?;
                Some((*id, crate::cmd::calendar::days_gone(event, days, &here)))
            })
            .collect();
        let mut seen = Vec::with_capacity(selection.events.len());
        selection.events.retain_mut(|item| {
            let Some(event) = mailbox.event(item.id) else { return false };
            // (A cancelled appointment can't be selected: one a server cancelled leaves the set,
            // and the rest stays usable.)
            if event.cancelled {
                return false;
            }
            if event.recurrence.is_none() {
                item.day = None;
            } else {
                let Some(day) = item.day else { return false };
                if gone.iter().any(|(id, days)| *id == item.id && days.contains(&day)) {
                    return false;
                }
            }
            if seen.contains(item) {
                return false;
            }
            seen.push(*item);
            true
        });
        let focus = selection.events.last().and_then(|item| {
            let event = mailbox.event(item.id)?;
            let date = item.day.map_or(event.start.date, |day| event.occurrence_times(day, &here).0.date);
            Some((item.id, date))
        });
        selection.event = focus.map(|(id, _)| id);
        selection.event_day = focus.map(|(_, date)| date);
    }

    /// The groups kept for a folder that is gone go with it (#929), when an account is removed
    /// and its folders with it: there, and not at a folder deleted on its own, because an undo
    /// brings that folder back while preferences aren't put back with the mailbox. They would
    /// otherwise count against the folders that may keep groups, and the refusal the owner meets
    /// at the limit would name folders they no longer have.
    pub(crate) fn forget_gone_groups(&mut self) {
        if self.prefs.collapsed_groups.is_empty() {
            return;
        }
        let mb = &self.mailbox;
        self.prefs.collapsed_groups.retain(|folder, _| mb.folder(*folder).is_some());
    }

    /// The selected messages a command acts on one at a time (Mark Read, Flag, Categorize, Pin,
    /// Copy to Folder, Forward as Attachment): the selection, less any collapsed group's row,
    /// which is the switch that expands the group and stands for no message (#929). Unlike
    /// [`Session::acting_on`], a conversation's row here is its own message, as it has always
    /// been for these commands.
    pub fn selected_alone(&mut self) -> Vec<Id> {
        if self.sel.messages.is_empty() || !self.folds_now() {
            return self.sel.messages.clone();
        }
        let rows = self.rows();
        let hidden = self.hidden_in(&rows);
        self.sel.messages.iter().copied().filter(|id| !hidden.contains(id)).collect()
    }

    /// [`Session::selected_alone`] for a caller that can't fill the list's cache.
    pub fn selected_alone_now(&self) -> Vec<Id> {
        if self.sel.messages.is_empty() || !self.folds_now() {
            return self.sel.messages.clone();
        }
        // The list's own rows where they are current, so that this answers as `selected_alone`
        // does (they hold what is listed only because it is selected, #428) and Categorize
        // builds no second list; built afresh only where they aren't (#1318).
        let hidden = match self.rows_in_view() {
            Some(rows) => self.hidden_in(&rows),
            None => self.hidden_in(&crate::list::rows(self)),
        };
        self.sel.messages.iter().copied().filter(|id| !hidden.contains(id)).collect()
    }

    /// No selected message is hidden by a collapsed group (#929). A collapsed group is one row,
    /// the switch that expands it again, and it stands for itself alone: everything else of the
    /// group is out of sight, so it leaves the selection, the way collapsing the group takes it
    /// out. Where the focus was one of them, the group's row takes its place, so the keyboard
    /// carries on from there and Right opens the group again.
    ///
    /// This runs from [`Session::normalize`], after every command and whenever the mailbox
    /// changes, because a fold comes to hide a message in more ways than collapsing it: the
    /// groups turned off and on again, another arrangement and back, a search that ends, an undo
    /// that selects again, or mail arriving in a collapsed group and taking its row.
    pub(crate) fn drop_folded_selection(&mut self) {
        // The cheap questions first. Not the module in view: a selection made in Mail is still
        // the selection while the calendar is shown, and a command from an agent or the control
        // channel acts on it there, so a fold that comes over it while the owner is elsewhere
        // has to be caught all the same.
        if self.sel.messages.is_empty() || !self.folds_now() {
            return;
        }
        let rows = self.rows();
        let mut hidden = self.hidden_of_selection(&rows);
        // The groups' own rows stay selected: such a row is the switch that expands the group, and
        // the focus lands on it for the keyboard to carry on from there.
        hidden.retain(|m, head| m != head);
        if hidden.is_empty() {
            return;
        }
        // Looked up, not walked: Select All over a folder of a hundred thousand messages and then
        // Collapse All Groups would otherwise ask this once per selected message per hidden one.
        let head_of = |id: Id| hidden.get(&id).copied();
        let landed = self.sel.focus().and_then(head_of);
        self.sel.messages.retain(|id| head_of(*id).is_none());
        self.sel.whole.retain(|id| head_of(*id).is_none());
        match landed {
            // (The last selected is the focus, and the row is in the selection once.)
            Some(head) => {
                self.sel.messages.retain(|id| *id != head);
                self.sel.messages.push(head);
                self.sel.focus_row = Some((head, 0));
            }
            None => self.sel.focus_row = self.sel.focus_row.filter(|(id, _)| head_of(*id).is_none()),
        }
        self.sel.anchor_row = self.sel.anchor_row.filter(|(id, _)| head_of(*id).is_none()).or(self.sel.focus_row);
    }

    /// A command changed the mailbox and goes on to ask of the list (a message it brought in, to
    /// show): the list is built afresh when next asked for, not from before the change.
    pub(crate) fn list_due(&mut self) {
        self.rev += 1;
    }

    /// The mailbox was changed outside a command (mail arriving from a server): everything worked
    /// out from it (the message list, what is saved) is due again.
    pub fn mailbox_changed(&mut self) {
        self.rev += 1;
        self.dirty = true;
        // (Nothing of a file's is left that would sort the mail: what the owner makes from here on runs.
        // A rule only switched off is left.)
        if self.mailbox.from_file.rules_off && !self.mailbox.may_sort_mail() {
            self.mailbox.from_file.rules_off = false;
        }
        self.normalize();
    }

    /// The mailbox file holds the mailbox as it is now (it was just saved, or nothing changed
    /// since it was opened or saved): the messages being moved out of a server (a Microsoft
    /// account's, R3 spec S19, or an IMAP account's, #451) that are whole are whole in the file,
    /// and the server's copies may go. A host that saves by other means than `file.save` calls
    /// this when a save of the mailbox as it is now succeeded; the engine also notes it whenever
    /// it sees nothing unsaved.
    pub fn note_saved(&mut self) {
        let out = self.mailbox.moving_out_of_servers();
        let whole = out.iter().copied().filter(|id| self.mailbox.message(*id).is_some_and(|m| !m.unfetched));
        self.saved_whole.extend(whole.collect::<Vec<_>>());
        self.saved_whole.retain(|id| out.contains(id));
    }

    /// Whether the mailbox file is known to hold the mailbox as it is now.
    pub(crate) fn file_is_current(&self) -> bool {
        self.path.is_some() && !self.dirty
    }

    /// Keep `ids` on this device for the rest of the session whatever its limits say: messages the
    /// owner opened, or brought here from a search on the server, although they are older than
    /// their account's mail to keep offline (MB3.17). Until the mailbox is opened again; at most
    /// [`MOST_KEPT_FOR_NOW`] are held, and past that nothing more is kept this way.
    pub fn keep_for_now(&mut self, ids: impl IntoIterator<Item = Id>) {
        for id in ids {
            if self.kept_for_now.len() >= MOST_KEPT_FOR_NOW {
                break;
            }
            self.kept_for_now.insert(id);
        }
    }

    /// Whether message `id` is kept on this device for the session ([`Session::keep_for_now`]).
    pub fn kept_for_now(&self, id: Id) -> bool {
        self.kept_for_now.contains(&id)
    }

    /// Replace the mailbox (File › New, File › Open): history and selection start over. `from` is
    /// the file it comes from, compared with [`Session::path`] and never put there: the path is
    /// the caller's (File › Open sets it, a host that keeps the mailbox in a file of its own keeps
    /// it), because letting go of bodies and the word index are keyed on it.
    ///
    /// The groups kept collapsed are kept by the folder's id, and another mailbox file gives those
    /// ids to folders of its own (#929): kept, a heading of the one being left would collapse a
    /// group of a folder it was never meant for. So they go with the mailbox they belong to, and
    /// this is the one place that decides it, because every way to another mailbox while running
    /// comes through here. Start-up doesn't: the groups the settings keep are taken for whatever
    /// file the window starts with, as nothing there says which file they were kept for (#2432).
    /// Reading the same file back is not another mailbox, which is what Save does after it
    /// writes; a mailbox with no file of its own is one each time (File › New, a mailbox handed
    /// over as `data`).
    pub fn replace_mailbox(&mut self, mailbox: Mailbox, from: Option<std::path::PathBuf>) {
        self.put_steps_aside();
        if from.is_none() || from != self.path {
            self.prefs.collapsed_groups.clear();
        }
        self.put_dav_aside();
        self.mailbox = mailbox;
        self.resident.clear();
        // (Its messages are looked at for the first time, whatever their ids.)
        self.drawn_checked.clear();
        self.resident_bytes = 0;
        self.display_failed.clear();
        self.lifted.clear();
        self.search_pass = None;
        self.searched_for = None;
        self.saved_whole.clear();
        self.kept_for_now.clear();
        self.rules_unread.clear();
        if let Ok(lost) = self.lost_originals.get_mut() {
            lost.clear();
        }
        if let Ok(wanted) = self.dav_wanted.get_mut() {
            wanted.clear();
        }
        if let Ok(told) = self.told_held.get_mut() {
            told.clear();
        }
        // (The trust anchors stay: they are this computer's, not the mailbox's.)
        self.signatures.forget_messages();
        self.decryptions.forget_messages();
        self.graph_swept.clear();
        self.graph_aside_full.clear();
        self.graph_listed_short.clear();
        self.run_had.clear();
        self.graph_said.clear();
        self.jmap_read.clear();
        self.jmap_cut.clear();
        self.jmap_calendars_read.clear();
        self.auto_replies.clear();
        // When a calendar server was asked, and what of it was read, is of the old mailbox's accounts.
        self.dav_listed.clear();
        self.dav_asked.clear();
        self.dav_seen.clear();
        self.dav_sent.clear();
        self.dav_again.clear();
        self.dav_own_asked.clear();
        self.dav_asked_from.clear();
        self.dav_contacts = Default::default();
        // The background fetch's waits and offline flag were the old mailbox's.
        self.driver.fetch.forget();
        self.openings = self.openings.wrapping_add(1);
        // What the sync driver remembered is the old mailbox's: its accounts' ids may name others.
        self.driver.reset();
        // The message Undo Send waited on was the old mailbox's.
        self.undo_send = None;
        self.undo_send_step = None;
        self.pst_running = None;
        self.pst_tops.clear();
        self.history.clear();
        self.redo.clear();
        self.steps_moved = self.steps_moved.wrapping_add(1);
        self.sel = Selection::default();
        self.compose = None;
        self.composing.clear();
        self.view.folder = 0;
        self.view.search.clear();
        // Another mailbox starts with every conversation closed, though its folder has the same id.
        self.view.open.clear();
        // An account's id means another account there, or none.
        self.view.task_account = AccountChoice::All;
        self.view.people_account = AccountChoice::All;
        self.view.people_folder = None;
        self.dirty = false;
        self.rev += 1;
        self.normalize();
        self.find_opaque_to_read_again();
    }

    // ---- undo ----

    fn snapshot(&self, label: &'static str) -> Undo {
        Undo {
            token: Arc::new(()),
            label,
            mailbox: self.mailbox.clone(),
            touched: Default::default(),
            sel: self.sel.clone(),
            folder: self.view.folder,
            mail: false,
        }
    }

    /// [`Session::snapshot`] without the mailbox, for a command that doesn't change it
    /// ([`Session::run`]): never kept as a step of the history.
    fn snapshot_light(&self, label: &'static str) -> Undo {
        Undo {
            token: Arc::new(()),
            label,
            mailbox: Mailbox::default(),
            touched: Default::default(),
            sel: self.sel.clone(),
            folder: self.view.folder,
            mail: false,
        }
    }

    /// A .pst import that came in a batch at a time, kept as one step to undo: the mailbox as it
    /// is without the messages `added`, without the folders `made` that are empty then, and with
    /// the categories as they were (#815). What the owner did meanwhile stays as it is: a folder
    /// of the import that holds mail or a folder of the owner's stays, with them in it.
    #[cfg(test)]
    pub(crate) fn keep_import_step(
        &mut self,
        label: &'static str,
        added: &[Id],
        contacts: &[Id],
        made: &[Id],
        categories: Vec<mailcraft_model::Category>,
    ) {
        self.keep_import_step_with(label, added, contacts, &ImportedPlans::default(), made, categories);
    }

    /// As [`Session::keep_import_step`], for an import that brought events and to-dos too.
    pub(crate) fn keep_import_step_with(
        &mut self,
        label: &'static str,
        added: &[Id],
        contacts: &[Id],
        plans: &ImportedPlans,
        made: &[Id],
        categories: Vec<mailcraft_model::Category>,
    ) {
        if added.is_empty() && contacts.is_empty() && plans.is_empty() && made.is_empty() && categories == self.mailbox.categories {
            return;
        }
        let mut before = self.snapshot(label);
        for id in added {
            before.mailbox.messages.remove(id);
        }
        // (Only the contacts the import put in: the owner's own, put in or changed since, stay.)
        for id in contacts {
            before.mailbox.contacts.remove(id);
        }
        for id in &plans.events {
            before.mailbox.events.remove(id);
        }
        for id in &plans.tasks {
            before.mailbox.tasks.remove(id);
        }
        for id in &plans.notes {
            before.mailbox.notes.remove(id);
        }
        for id in &plans.journal {
            before.mailbox.journal.remove(id);
        }
        // A calendar it made goes too, unless the owner has put something in it since.
        if let Some(id) = plans.calendar
            && !before.mailbox.events.values().any(|e| e.calendar == id)
        {
            before.mailbox.calendars.retain(|c| c.id != id);
        }
        // The folders it made, deepest first (each was made after its parent), that hold nothing
        // once its mail is out: not a message, not a folder.
        let holding: HashSet<Id> = before.mailbox.messages.values().map(|m| m.folder).collect();
        let mut children: HashMap<Id, usize> = HashMap::new();
        for f in &before.mailbox.folders {
            if let Some(p) = f.parent {
                *children.entry(p).or_default() += 1;
            }
        }
        let mut gone = Vec::new();
        for id in made.iter().rev() {
            if holding.contains(id) || children.get(id).copied().unwrap_or(0) > 0 {
                continue;
            }
            if let Some(p) = before.mailbox.folder(*id).and_then(|f| f.parent)
                && let Some(n) = children.get_mut(&p)
            {
                *n = n.saturating_sub(1);
            }
            gone.push(*id);
        }
        before.mailbox.remove_folders(&gone);
        before.mailbox.categories = categories;
        before.touched = crate::undo::touched(&before.mailbox, &self.mailbox);
        before.mail = true;
        self.history.push(before);
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
        self.redo.clear();
        self.steps_moved = self.steps_moved.wrapping_add(1);
        self.dirty = true;
    }

    /// Whether a .pst import is putting its mail in, batch by batch (Undo waits).
    pub fn importing_pst(&self) -> bool {
        self.pst_running.is_some()
    }

    /// Whether an import is reading a file and writing its content beside the mailbox file, which
    /// stays where and as it is meanwhile.
    pub fn importing(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.mbox_reading.strong_count() > 0 || self.tree_reading.strong_count() > 0 {
            return true;
        }
        self.importing_pst()
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// What Undo would undo (`Delete`, `Move to Folder`).
    pub fn undo_label(&self) -> Option<&'static str> {
        self.history.last().map(|u| u.label)
    }

    pub fn redo_label(&self) -> Option<&'static str> {
        self.redo.last().map(|u| u.label)
    }

    /// A run of `account` that ends without its last piece (an Inbox check that gave way to a run
    /// the owner asked for, a job whose thread ended early): what the account had before the run's new mail is let go of, so that
    /// its next run starts from what it has then (#566), and what the run was to say at its end,
    /// which is not its next run's to say (#3299 review).
    pub fn end_run_unfinished(&mut self, account: Id) {
        self.run_had.remove(&account);
        self.graph_said.remove(&account);
    }

    /// Forget every undo and redo step: the mailbox as it was then is not what the mail server
    /// has any more (changes were pushed, mail was sent), and going back to it would undo here
    /// what can't be undone there.
    pub fn forget_history(&mut self) {
        self.history.clear();
        self.redo.clear();
        // (Nor the counts' messages from before: nothing in memory names what is gone. They are
        // brought in step with the mailbox as it is first: a sync moves what it sent to Sent
        // Items before it says the mailbox changed, #3025 review.)
        let seen = self.counts_seen.take();
        if self.counts_caught_up(seen) {
            self.counts_seen_again();
        }
        self.steps_moved = self.steps_moved.wrapping_add(1);
    }

    /// What a server said last of the sign-in `identity` of `account` (#1556,
    /// [`crate::cmd::account::sign_in_identity`]), in every step in which the account signs in so:
    /// it is the server's word, not the owner's change, and an undo that gives a sign-in back,
    /// however many steps on, says what was last said of that one.
    pub(crate) fn sign_in_word_in_steps(&mut self, account: Id, identity: &str, needed: bool) {
        for step in self.history.iter_mut().chain(self.redo.iter_mut()) {
            for a in step.mailbox.accounts.iter_mut().filter(|a| a.id == account && a.sign_in_needed != needed) {
                if crate::cmd::account::sign_in_identity(a) == identity {
                    a.sign_in_needed = needed;
                }
            }
        }
    }

    /// A server said how the sending of these messages went: what they are held with is its word
    /// from now on, and no step's to put back or take away (#3632).
    pub(crate) fn hold_is_the_servers(&mut self, ids: &[Id]) {
        for step in self.history.iter_mut().chain(self.redo.iter_mut()).filter(|_| !ids.is_empty()) {
            step.touched.forget_hold(ids);
        }
    }

    /// Changes with every step done, undone, redone or forgotten: a question about the next
    /// undo or redo is about that step only while this stays the same (#473).
    pub fn undo_steps_moved(&self) -> u64 {
        self.steps_moved
    }

    /// Identity of the next step, for host-local settings that must follow that operation.
    /// A weak reference expires when the step leaves both stacks; no mailbox data is exposed.
    pub fn undo_token(&self, redo: bool) -> Option<std::sync::Weak<()>> {
        (if redo { &self.redo } else { &self.history }).last().map(|u| Arc::downgrade(&u.token))
    }

    /// What the last undo or redo couldn't do, in words (empty when it did everything).
    pub fn undo_said(&self) -> &[String] {
        &self.undo_said
    }

    /// Go to the mailbox of `u`. A Microsoft account's mail stays in step with its server: what
    /// the server last said is kept, so the next run sends the reverse ([`crate::undo`]).
    /// The events whose categories the step undone (or redone) changed and whose servers were
    /// to be told of it are told again, the other way (#661): mail and to-dos need nothing of the
    /// kind, as what differs from the server's copy goes by itself, but an event's change goes
    /// only when it is noted. One changed since (by its server, say) is left alone. One whose
    /// change went has a change that waited before the step dropped: it went with it, and the
    /// server has what the step left, which the change noted again starts from. One whose change
    /// is still waiting, or on its way with its answer to come or lost, may be on its server as
    /// the step left it or not, so it is told either way, and the name the step gave isn't
    /// deleted there while the event there may have it: a change of it that waited before the
    /// step, which the undo puts back, sends the categories again, and without one a change is
    /// noted again. (That sends the server what it has when the step's change never went, and
    /// the answer to the step's change is taken in against it; should the server refuse the
    /// step's change, the event keeps the categories put back here.) Only the categories go, which
    /// writes to nobody, and only to a calendar that may be changed by what its server last said
    /// (the calendars put back are as they were). A change is this event's by its id here and its
    /// server's id for it both: another account's server may use the same id.
    fn tell_events_again(&mut self, now: &Mailbox, touched: &crate::undo::Touched) {
        use mailcraft_model::remote::{EventChange, EventChangeKind};
        let offset_at = crate::cmd::remote::offset_of(self);
        let mut no_room = 0u64;
        let waiting =
            |c: &EventChange, id: Id, remote: &str| c.kind == EventChangeKind::Update && c.event == id && !c.remote.is_empty() && c.remote == remote;
        for (id, left) in touched.event_categories() {
            let (Some(was), Some(is)) = (now.events.get(id), self.mailbox.events.get(id).cloned()) else { continue };
            if was.categories != *left
                || is.categories == was.categories
                || !touched.told_event(*id)
                || crate::cmd::remote::writable(now, was.calendar).is_err()
            {
                continue;
            }
            if now.event_changes.iter().any(|c| waiting(c, *id, &was.origin.id))
                && let Some(put_back) = self.mailbox.event_changes.iter_mut().find(|c| waiting(c, *id, &is.origin.id))
            {
                if let Some(base) = put_back.base.as_deref_mut() {
                    base.categories.clone_from(&was.categories);
                }
                continue;
            }
            self.mailbox.event_changes.retain(|c| !waiting(c, *id, &is.origin.id));
            let mut there = (*is).clone();
            there.categories.clone_from(&was.categories);
            if crate::cmd::remote::note_changed(&mut self.mailbox, &there, &offset_at).is_err() {
                no_room = no_room.saturating_add(1);
            }
        }
        if no_room > 0 {
            let lang = self.interface_language;
            let line = lang.tn(
                no_room,
                "{n} event keeps its categories as they were on its server: too many changes are waiting to be sent.",
                "{n} events keep their categories as they were on their servers: too many changes are waiting to be sent.",
            );
            self.undo_said.push(mailcraft_i18n::fmt(line, &[("n", &no_room.to_string())]));
        }
    }

    fn swap(&mut self, u: Undo) -> Undo {
        let now = std::mem::take(&mut self.mailbox);
        let (back, said) = crate::undo::keep_in_step(u.mailbox, &u.touched, &now, self.interface_language);
        self.mailbox = back;
        crate::sync_driver::keep_waits(&mut self.mailbox.accounts, &now.accounts);
        // (A calendar server's read under way says only what is new since events that a calendar
        // put back hasn't, or that went with a change of zone: it isn't taken in, #209.)
        let mut behind: std::collections::BTreeSet<Id> = crate::undo::dav_back(&self.mailbox, &now).map(|(account, _)| account).collect();
        // (What went may be gone from the server: whether it is there is asked at the next read.)
        self.dav_listed.retain(|account, _| !behind.contains(account));
        if self.mailbox.zone != now.zone {
            behind.extend(self.mailbox.accounts.iter().filter(|a| a.dav.is_some()).map(|a| a.id));
        }
        for account in behind {
            let generation = self.dav_generation.entry(account).or_default();
            *generation = generation.wrapping_add(1);
        }
        // (A calendar of its server's that this mailbox lacks is asked for at once, not at the
        // next listing in its turn.)
        for c in now.calendars.iter().filter(|c| crate::cmd::remote::from_dav(&now, c)) {
            if !self.mailbox.calendars.iter().any(|have| (have.origin.account, &have.origin.id) == (c.origin.account, &c.origin.id)) {
                self.dav_listed.remove(&c.origin.account);
            }
        }
        self.recount(&now);
        // The counts of the mailbox as it was, brought in step with what this puts back, under
        // the revision after (rather than counted again over every message).
        let counted = (self.rev, now.messages.len());
        let changes: Vec<(Id, Option<Arc<Message>>, Option<Arc<Message>>)> =
            self.mailbox.messages.changes(&now.messages).into_iter().map(|(id, a, b)| (id, a.cloned(), b.cloned())).collect();
        // A message put back as an older build read it (from before it was read again) is read
        // again at the next command.
        self.note_to_read_again(changes.iter().map(|(id, _, _)| *id));
        let after = (self.rev + 1, self.mailbox.messages.len());
        self.counts_cache = self
            .counts_cache
            .take()
            .filter(|(at, _)| *at == counted)
            .and_then(|(_, mut counts)| Arc::make_mut(&mut counts).apply(&changes).then_some((after, counts)));
        self.undo_said = said;
        self.tell_events_again(&now, &u.touched);
        let gone = crate::cmd::dav_sync::after_undo(&mut self.mailbox, &now);
        if gone > 0 {
            let line = self.interface_language.tn(
                gone as u64,
                "The deletion of {n} event had been sent to its calendar server before it was undone: if the server took it, the event is gone.",
                "The deletions of {n} events had been sent to their calendar server before they were undone: those it took are gone.",
            );
            self.undo_said.push(mailcraft_i18n::fmt(line, &[("n", &gone.to_string())]));
        }
        // (A read that is out was asked before this: what it brings is taken in, and asked again.)
        for (token, _) in self.dav_asked_from.values_mut().flat_map(|from| from.values_mut()) {
            token.push('\n');
        }
        // The contacts it puts back go to their servers as such (#1917): undone after a change
        // went up, the server is told the opposite.
        let (no_room, read_only) = crate::cmd::contacts_remote::after_undo(&mut self.mailbox, &now, &u.touched);
        if no_room > 0 {
            let line = self.interface_language.tn(
                no_room as u64,
                "{n} contact isn't undone: too many changes are waiting to be sent to its server.",
                "{n} contacts aren't undone: too many changes are waiting to be sent to their servers.",
            );
            self.undo_said.push(mailcraft_i18n::fmt(line, &[("n", &no_room.to_string())]));
        }
        if read_only > 0 {
            let line = self.interface_language.tn(
                read_only as u64,
                "{n} contact isn't undone: its contacts folder can only be read now.",
                "{n} contacts aren't undone: their contacts folders can only be read now.",
            );
            self.undo_said.push(mailcraft_i18n::fmt(line, &[("n", &read_only.to_string())]));
        }
        // Where each message is, is looked at afresh.
        self.graph_index = Default::default();
        self.ews_run_cut.clear();
        self.ews_run_read.clear();
        self.run_had.clear();
        let mail = u.mail;
        let mut cur = Undo {
            token: u.token,
            label: u.label,
            mailbox: now,
            touched: Default::default(),
            sel: std::mem::replace(&mut self.sel, u.sel),
            folder: self.view.folder,
            mail,
        };
        self.rev += 1;
        self.restored = self.restored.wrapping_add(1);
        self.dirty = true;
        // What the step puts back is by its clock, and the settle moves it to this one (as
        // `normalize` would). The subscribed calendars' events are now's (`subscribed_stay`), by
        // the step's clock only to come through that move, which one at a time that clock can't
        // show doesn't come through whole: after it they are as now has them (#1709).
        if self.mailbox.zone != cur.mailbox.zone {
            self.settle_zone();
            if self.mailbox.zone == cur.mailbox.zone {
                // (The settle dated a selected one-off by its times as they came through it: put
                // back as now has it, it may start on another day.)
                let day = |s: &Self| s.sel.event.and_then(|id| s.mailbox.event(id)).filter(|e| e.recurrence.is_none()).map(|e| e.start.date);
                let dated = day(self);
                crate::undo::subscribed_as_now(&mut self.mailbox, &cur.mailbox);
                if day(self) != dated {
                    self.sel.event_day = day(self);
                }
            }
        }
        // Undone, the step is to be done again from here: what that does is the way back (with
        // the events it told their servers of again), but for the subscribed calendars' events,
        // put back as now has them (#1709). Told apart once both are by one clock: by two, every
        // event at a time would count as the step's (#3086).
        cur.touched = crate::undo::touched(&cur.mailbox, &self.mailbox).without_subscribed(&cur.mailbox);
        cur.touched.redo = !u.touched.redo;
        // (Only then the list: a search in it reads texts in from the disk, which isn't the step's.)
        if mail {
            self.view.folder = u.folder;
            // What it selects again is in the list (#485), in its folder when that isn't the one in
            // view, and in sight: a step taken back is asked for from outside the list (#929).
            self.show_selected(true);
        } else {
            // A step that changed no mail (a task, an appointment) leaves the message list as it
            // is, and what is selected in it (#485).
            self.sel.messages_of(&cur.sel);
        }
        // The contact selected again is shown in People's list (#631): a New Contact that moved
        // the list to this computer, undone, has it back on the account it showed.
        if let Some(contact) = self.sel.contact {
            crate::cmd::people::reveal(self, contact);
        }
        self.normalize();
        // Undo and Redo put a selection back and open nothing. A message waiting for File ›
        // Options' seconds (#1757) waits no more once the selection is another: the window would
        // go on with the seconds it counted, and a Redo that selects it again would have it marked
        // read early (#2004).
        if self.sel.messages != cur.sel.messages {
            self.waiting_read = None;
        }
        cur
    }

    /// Whether undoing the last step (or redoing, `redo`) would take away the event, contact or
    /// task `item` as it is now (#494: what the owner is changing in a window or the dialog goes
    /// with it). Worked out of the mailbox the undo runs on (`Session::as_run_finds`).
    pub fn undo_removes(&self, redo: bool, item: Id) -> bool {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return false };
        let ahead = self.as_run_finds();
        let now: &Mailbox = &ahead;
        let uid = |m: &Mailbox| m.event(item).map(|e| e.uid.clone());
        // (An event or a contact the step didn't touch stays, as undo leaves it (#1674): the
        // step's snapshot may hold fewer, or other, than there are now, since a download.)
        let event = uid(now).is_some() && uid(&step.mailbox) != uid(now) && crate::undo::event_as_then(&step.mailbox, &step.touched, now, item);
        let there = |m: &Mailbox| m.event(item).is_some() || m.task(item).is_some();
        let other = now.task(item).is_some() && !there(&step.mailbox);
        let contact = now.contact(item).is_some() && step.mailbox.contact(item).is_none() && step.touched.changed_contact(item);
        event || other || contact
    }

    /// Whether undoing the last step (or redoing, `redo`) would put back another version of the
    /// message `message`, or take it away (#494: the draft of the message the owner is writing).
    pub fn undo_changes_message(&self, redo: bool, message: Id) -> bool {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return false };
        match (step.mailbox.messages.get(&message), self.mailbox.messages.get(&message)) {
            (Some(then), Some(now)) => !Arc::ptr_eq(then, now) && then != now,
            (then, now) => then.is_some() != now.is_some(),
        }
    }

    /// How undoing the last step (or redoing, `redo`) would change the message `message` (#950):
    /// `(takes it away, puts it in an Outbox)`.
    pub fn undo_takes_or_queues(&self, redo: bool, message: Id) -> (bool, bool) {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return (false, false) };
        match step.mailbox.messages.get(&message) {
            None => (true, false),
            Some(then) => (false, step.mailbox.folder(then.folder).is_some_and(|f| f.kind == mailcraft_model::FolderKind::Outbox)),
        }
    }

    /// Whether undoing the last step (or redoing, `redo`) would bring back the owner's word for a Public
    /// key, which nobody else gives: say again where it came from, though its address is one it doesn't
    /// count for today or the key is Verified too, or leave it vouched for when it isn't now, whatever of
    /// the step does that. Worked out as the undo would, on a copy, as for [`Session::undo_takes`].
    pub fn undo_vouches(&self, redo: bool) -> bool {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return false };
        let now = self.as_run_finds();
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &now, self.interface_language);
        use mailcraft_model::public_keys::PublicKey;
        let vouched = |mb: &Mailbox, at: &str, k: &PublicKey| k.vouched(mb.takes_mail_at(at));
        back.public_keys.iter().any(|(at, keys)| {
            keys.iter().any(|k| {
                let same = |n: &&PublicKey| n.format == k.format && n.fingerprint == k.fingerprint;
                let today = now.public_keys.of(at).iter().find(same);
                (k.source.is_owners_word() && today.is_none_or(|n| n.source != k.source))
                    || (vouched(&back, at, k) && !today.is_some_and(|n| vouched(&now, at, n)))
            })
        })
    }

    /// The drafts that undoing the last step (or redoing, `redo`) would take away, or put back
    /// as they were before (#494): what was written in them since would be lost with it.
    pub fn undo_drafts(&self, redo: bool) -> Vec<Id> {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        let then = &step.mailbox.messages;
        self.mailbox
            .messages
            .iter()
            .filter(|(id, m)| m.draft && then.get(id).is_none_or(|t| !Arc::ptr_eq(t, m) && t != *m))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The messages that undoing the last step (or redoing, `redo`) would take away, drafts among
    /// them: for the owner's question, which names them. A copy or an import undone, a permanent
    /// delete redone (#473), as `mail.delete` asks for the ones it deletes for good. A server
    /// account's copy goes to Deleted Items instead, which is not a removal; a copy not yet made on
    /// the server is dropped, so that asks (fails closed).
    pub fn undo_taken(&self, redo: bool) -> Vec<Id> {
        self.undo_takes(redo).0
    }

    /// What undoing the last step (or redoing, `redo`) would take away: the messages, drafts
    /// among them, and the contacts, events, tasks, calendars and categories, each of those
    /// named by its kind and id (a category by its name). Read off the mailbox the undo itself
    /// makes, by the merge it runs (on a copy, O(n), once for both), from the mailbox it runs on
    /// (`Session::as_run_finds`: the zone settled, #1674). A key difference with the step's mailbox
    /// alone is not enough, since the merge keeps mail that came down since and can drop one that
    /// both have.
    pub fn undo_takes(&self, redo: bool) -> (Vec<Id>, Vec<String>) {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return (Vec::new(), Vec::new()) };
        let ahead = self.as_run_finds();
        let now: &Mailbox = &ahead;
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, now, self.interface_language);
        let taken = now.messages.keys().filter(|k| !back.messages.contains_key(k)).copied().collect();
        let categories_gone = |now: &[Category], to: &[Category]| -> Vec<String> {
            now.iter().filter(|c| !to.iter().any(|t| t.name.to_lowercase() == c.name.to_lowercase())).map(|c| c.name.to_lowercase()).collect()
        };
        let mut gone: Vec<String> = Vec::new();
        gone.extend(now.contacts.keys().filter(|k| !back.contacts.contains_key(*k)).map(|k| format!("contact {k}")));
        gone.extend(now.events.keys().filter(|k| !back.events.contains_key(*k)).map(|k| format!("event {k}")));
        gone.extend(now.tasks.keys().filter(|k| !back.tasks.contains_key(*k)).map(|k| format!("task {k}")));
        gone.extend(now.notes.keys().filter(|k| !back.notes.contains_key(*k)).map(|k| format!("note {k}")));
        gone.extend(now.journal.keys().filter(|k| !back.journal.contains_key(*k)).map(|k| format!("journal entry {k}")));
        gone.extend(now.calendars.iter().filter(|c| !back.calendars.iter().any(|t| t.id == c.id)).map(|c| format!("calendar {}", c.id)));
        gone.extend(categories_gone(&now.categories, &back.categories).into_iter().map(|n| format!("category {n}")));
        // An account's own list the undo doesn't keep is taken away whole.
        for (id, list) in &now.account_categories {
            let to = back.account_categories.get(id).map(Vec::as_slice).unwrap_or_default();
            gone.extend(categories_gone(list, to).into_iter().map(|n| format!("category {id} {n}")));
        }
        (taken, gone)
    }

    /// The categories that undoing (`redo`: redoing) would have a job delete on their account's
    /// server (#661), which nothing had to be deleted there before: known there, and off the list
    /// here, kept here alone or written in other letters after it. Worked out as the undo would, on a copy, as for
    /// [`Session::undo_takes`].
    pub fn undo_deletes_categories(&self, redo: bool) -> Vec<String> {
        self.undo_category_deletes(redo).into_iter().map(|(_, name)| name).collect()
    }

    /// Whether undoing (`redo`: redoing) would take away contacts and the like for good besides
    /// the categories it has deleted in Outlook, which the owner's question names on their own
    /// (#661). Those are known by the label [`Session::undo_takes`] gives a category of an
    /// account's own list, each deletion standing for one item at most, so that two the label
    /// can't tell apart still leave one to be said; anything else, a category of another spelling
    /// too, is said as it is.
    pub fn undo_removes_more_than_outlooks(&self, redo: bool) -> bool {
        let mut outlook: Vec<String> =
            self.undo_category_deletes(redo).into_iter().map(|(owner, name)| format!("category {owner} {}", name.to_lowercase())).collect();
        self.undo_removed_items(redo).iter().any(|item| match outlook.iter().position(|o| o == item) {
            Some(i) => {
                outlook.swap_remove(i);
                false
            }
            None => true,
        })
    }

    /// [`Session::undo_deletes_categories`], each with the account whose server it is deleted on.
    fn undo_category_deletes(&self, redo: bool) -> Vec<(Id, String)> {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        // (No list written there, now or then: nothing to work out.)
        if self.mailbox.category_writes.is_empty() && step.mailbox.category_writes.is_empty() {
            return Vec::new();
        }
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        let same = mailcraft_model::sync::same_category;
        // What a job is to delete there: known there and not on the list here (or kept here
        // alone), or on it in other letters (`Some`: those), which the server can't rename: it is
        // deleted there and made again.
        let to_delete = |mb: &Mailbox, owner: Id| -> Vec<(String, Option<String>)> {
            let (Some(synced), Some(list)) = (mb.synced_categories.get(&owner), mb.account_categories.get(&owner)) else { return Vec::new() };
            let mut out = Vec::new();
            for was in synced {
                match list.iter().find(|c| same(&c.name, &was.name)).filter(|c| !mb.category_is_local(owner, &c.name)) {
                    None => out.push((was.name.clone(), None)),
                    Some(c) if c.name != was.name => out.push((was.name.clone(), Some(c.name.clone()))),
                    Some(_) => {}
                }
            }
            out
        };
        let mut names = Vec::new();
        for owner in back.category_writes.iter().filter(|id| back.synced_categories.contains_key(id)) {
            let already = to_delete(&self.mailbox, *owner);
            // Deleted there already, or written there in the same other letters already.
            let is_new = |(name, respelled): &(String, Option<String>)| {
                !already.iter().any(|(a, again)| same(a, name) && (again.is_none() || again == respelled))
            };
            names.extend(to_delete(&back, *owner).into_iter().filter(is_new).map(|(name, _)| (*owner, name)));
        }
        names
    }

    /// What undoing (`redo`: redoing) would put back besides mail and the like: the accounts, or
    /// the rules and signatures, as they were; or a draft, taken away or as it was before. For
    /// the agent gate, which asks the owner first.
    pub fn undo_reverts(&self, redo: bool) -> Option<crate::agent::Class> {
        self.undo_reverts_with(redo, || {
            !self.undo_places(redo).is_empty() || !self.undo_places_events(redo).is_empty() || !self.undo_rules_onto_server(redo).is_empty()
        })
    }

    /// [`Session::undo_reverts`], told by `onto` whether the step puts mail, an appointment or a
    /// rule on its way onto another account's server ([`Session::undo_places`],
    /// [`Session::undo_places_events`], [`Session::undo_rules_onto_server`]),
    /// for a question that has worked those out already: each works the undo out on a copy.
    pub(crate) fn undo_reverts_with(&self, redo: bool, onto: impl FnOnce() -> bool) -> Option<crate::agent::Class> {
        use crate::agent::Class;
        let step = if redo { self.redo.last() } else { self.history.last() }?;
        let (to, now) = (&step.mailbox, &self.mailbox);
        // (What an account's server said its mailbox takes mail at is no part of it: the undo
        // leaves it, #3005 review.)
        if crate::undo::accounts_change(to, now) {
            return Some(Class::Accounts);
        }
        if self.undo_sends_items(redo) || !self.undo_sends_mail(redo).is_empty() {
            return Some(Class::Send);
        }
        // A message or an appointment the step puts on its way onto another account's server
        // again, or a rule it brings back or switches on that files mail there (#566): an agent's
        // move there, or its rule that does, is a send too.
        if onto() {
            return Some(Class::Send);
        }
        // Mail it puts into Sent Items on a server, and contacts it puts back there:
        // an agent's move there, or its change of them, asks.
        if !self.undo_reaches_servers(redo).is_empty() {
            return Some(Class::Send);
        }
        // A category kept on this computer alone that the step has go to Outlook (#661), as Add
        // to Outlook asks.
        if !self.undo_sends_categories(redo).is_empty() {
            return Some(Class::Send);
        }
        // So does one it has made in Outlook again, or given another colour there: a deletion or
        // a rename undone after it went there, a new one or a colour redone (#661).
        if !self.undo_makes_categories(redo).is_empty() {
            return Some(Class::Send);
        }
        // And what it puts where other people read it within one account.
        if crate::agent::undo_puts(self, redo) {
            return Some(Class::Send);
        }
        // And one that has a server give its own mail and events another name (#851), as the
        // rename asks.
        if !self.undo_renames_on_server(redo).is_empty() {
            return Some(Class::Send);
        }
        // And one the rules it puts back give mail, as the rule calls ask.
        if !self.undo_rules_make_categories(redo).is_empty() {
            return Some(Class::Send);
        }
        if self.undo_deletes(redo) {
            return Some(Class::Delete);
        }
        self.undo_changes_settings(redo).then_some(Class::Settings)
    }

    /// Whether undoing (`redo`: redoing) puts back rules, signatures, Safe and Blocked Senders or
    /// Public keys: a change of settings, whatever else it does (#661).
    pub fn undo_changes_settings(&self, redo: bool) -> bool {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return false };
        let (to, now) = (&step.mailbox, &self.mailbox);
        // (Public keys imported or removed, #30: the keys Digital signatures are checked with.)
        to.rules != now.rules
            || to.signatures != now.signatures
            || to.junk != now.junk
            || to.junk_accounts != now.junk_accounts
            || to.organisation_domains != now.organisation_domains
            || step.touched.changed_keys()
    }

    /// The changes to events that write to people and that undoing (`redo`: redoing) brings back:
    /// those of the step that the mailbox hasn't got.
    fn undo_sent_changes(&self, redo: bool) -> impl Iterator<Item = &mailcraft_model::remote::EventChange> {
        let step = if redo { self.redo.last() } else { self.history.last() };
        step.into_iter().flat_map(|step| crate::agent::new_sends(&self.mailbox, &step.mailbox))
    }

    /// Whom those changes write to, for the owner's question about the step: the people a meeting
    /// is forwarded to, the organizer it is answered to, else everybody invited to it, before the
    /// change or after it.
    pub(crate) fn undo_writes_to(&self, redo: bool) -> Vec<String> {
        use mailcraft_model::remote::EventChangeKind;
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        let mut who = Vec::new();
        for c in self.undo_sent_changes(redo) {
            for event in step.mailbox.event(c.event).into_iter().chain(c.base.as_deref()) {
                match c.kind {
                    EventChangeKind::Forward => {}
                    EventChangeKind::Respond => who.extend(event.organizer.iter().map(|a| a.email.clone())),
                    _ => who.extend(event.attendees.iter().map(|a| a.address.email.clone())),
                }
            }
            who.extend(c.to.iter().map(|a| a.email.clone()));
        }
        who.retain(|email| !email.trim().is_empty());
        who
    }

    /// Whether undoing (`redo`: redoing) puts back a change that other people see or that goes to
    /// an account's To Do: a meeting's, a to-do's in a list shared with other people, a to-do put
    /// in an account's To Do, or the owner's answer about local to-dos.
    pub fn undo_sends_items(&self, redo: bool) -> bool {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return false };
        let (to, now) = (&step.mailbox, &self.mailbox);
        // A send-bearing change to an event that the mailbox hasn't got: the step brings it back.
        crate::agent::sends_events(now, to)
            // A to-do in a list shared with other people that the step changes, brings back or
            // removes.
            || crate::agent::changes_shared_tasks(now, to)
            // A to-do the step puts in an account's To Do, or the owner's answer about local
            // to-dos.
            || crate::agent::places_tasks(now, to)
    }

    /// The categories of a list kept in step with Outlook, kept on this computer alone now, that
    /// undoing (`redo`: redoing) would have go to Outlook (#661): the step took them off what is
    /// kept here, as Add to Outlook does, and the next job makes them there. Worked out as the
    /// undo would, on a copy, as for [`Session::undo_deletes_categories`]; each name once.
    pub fn undo_sends_categories(&self, redo: bool) -> Vec<String> {
        if self.mailbox.local_categories.is_empty() {
            return Vec::new();
        }
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        let same = mailcraft_model::sync::same_category;
        let mut names: Vec<String> = Vec::new();
        for (owner, local) in &self.mailbox.local_categories {
            let (Some(synced), Some(list)) = (back.synced_categories.get(owner), back.account_categories.get(owner)) else { continue };
            for name in local {
                // (One the server has is not sent there: an address the step changed is the other
                // mailbox's, whose server may have it.)
                let goes =
                    list.iter().any(|c| same(&c.name, name)) && !back.category_is_local(*owner, name) && !synced.iter().any(|c| same(&c.name, name));
                if goes && !names.iter().any(|n| same(n, name)) {
                    names.push(name.clone());
                }
            }
        }
        names
    }

    /// The categories of a list kept in step with Outlook that undoing (`redo`: redoing) would
    /// have the next job make in Outlook (`true`) or give another colour there (`false`), and that
    /// it wouldn't now (#661): a deletion or a rename undone after it went there, a new one or a
    /// colour redone. Besides those [`Session::undo_sends_categories`] names, kept on this computer
    /// only now. Worked out as the undo would, on a copy, as for
    /// [`Session::undo_deletes_categories`]; each name once.
    pub fn undo_makes_categories(&self, redo: bool) -> Vec<(String, bool)> {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        // (No list written there, now or then: nothing to work out.)
        if self.mailbox.category_writes.is_empty() && step.mailbox.category_writes.is_empty() {
            return Vec::new();
        }
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        let same = mailcraft_model::sync::same_category;
        let mut out: Vec<(String, bool)> = Vec::new();
        for owner in back.category_writes.iter().filter(|id| back.synced_categories.contains_key(id)) {
            let already = self.mailbox.categories_to_write(*owner);
            for (name, made) in back.categories_to_write(*owner) {
                // Going there anyway, or sent from this computer (said on its own).
                let going = already.iter().any(|(n, m)| same(n, &name) && *m == made);
                if !going && !self.mailbox.category_is_local(*owner, &name) && !out.iter().any(|(n, _)| same(n, &name)) {
                    out.push((name, made));
                }
            }
        }
        out
    }

    /// The renames of categories that undoing (`redo`: redoing) would have a server carry out on
    /// its own mail and events (#851): a rename taken back after its new name reached the server,
    /// as the account, the old name and the one given again in its place. Also while the list may
    /// not be changed on its server just now: the rename waits, and goes when it may again.
    pub fn undo_renames_on_server(&self, redo: bool) -> Vec<(Id, String, String)> {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        if self.mailbox.synced_categories.is_empty() && step.mailbox.synced_categories.is_empty() {
            return Vec::new();
        }
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        let mut out = Vec::new();
        for (owner, sweeps) in &back.category_sweeps {
            // (Only what waits now: one that stopped waiting and is kept until the list's next
            // job starts again with the undo.)
            let now = self.mailbox.standing_sweeps(*owner);
            for s in sweeps.iter().filter(|s| !now.iter().any(|n| n.from == s.from && n.to == s.to)) {
                out.push((*owner, s.from.clone(), s.to.clone()));
            }
        }
        out
    }

    /// The categories the rules that undoing (`redo`: redoing) puts back give mail and put on a list
    /// kept in step with Outlook that hasn't got them, each with that list's account, so that the
    /// next job makes them there (#661); and those the rules give the mail that a step putting back
    /// what they read (the Safe or Blocked Senders, an account's address) lets reach them, or
    /// all of them when it changes a list of categories (#566). None when the step leaves the
    /// rules, what they read and the lists as they are.
    pub fn undo_rules_make_categories(&self, redo: bool) -> Vec<(String, Id)> {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        if step.mailbox.rules == self.mailbox.rules && !crate::agent::undo_changes_what_rules_read(&self.mailbox, &step.mailbox) {
            return Vec::new();
        }
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        crate::agent::undo_rules_in_outlook(&self.mailbox, &back)
    }

    /// The messages that undoing the last step (or redoing it, `redo`) puts on their way
    /// ([`crate::agent::put_on_their_way`]), as they would be then, and whether each came with a mailbox
    /// file. By the merge the undo runs, on a copy, as [`Session::undo_places`].
    pub fn undo_sends_mail(&self, redo: bool) -> Vec<(Arc<Message>, bool)> {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        crate::agent::put_on_their_way(&self.mailbox, &back).into_iter().map(|m| (m.clone(), back.mail_came(&m))).collect()
    }

    /// The accounts on whose servers undoing the last step (or redoing, `redo`) puts a message on
    /// its way again: one brought back that waits to be made there and doesn't wait now (#566).
    /// Read off the queue the undo itself makes, by the merge it runs (on a copy, O(n)).
    pub fn undo_places(&self, redo: bool) -> Vec<Id> {
        use mailcraft_model::Queued;
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        let waits = |q: &Queued| match q {
            Queued::PlaceMessage { account, message, .. } => Some((*account, *message)),
            _ => None,
        };
        let now: std::collections::BTreeSet<(Id, Id)> = self.mailbox.queued.iter().filter_map(waits).collect();
        let mut onto: Vec<Id> = back.queued.iter().filter_map(waits).filter(|w| !now.contains(w)).map(|(account, _)| account).collect();
        onto.sort_unstable();
        onto.dedup();
        onto
    }

    /// The appointments that undoing the last step (or redoing, `redo`) puts on their way to an
    /// account's server that hasn't got them now, each with that
    /// account: one that waits to be made there after it, and is not that account's
    /// now (a copy brought back, or one put in the account's calendar again), as
    /// [`Session::undo_places`] reads a message. Where it came from is no matter: the owner took
    /// it back, or away. One that goes from a calendar of the account to another of its calendars
    /// is there already. Worked out on the mailbox the step will run on, as [`Session::undo_takes`].
    pub(crate) fn undo_places_events(&self, redo: bool) -> Vec<(Id, Arc<mailcraft_model::Event>)> {
        use mailcraft_model::remote::EventChangeKind::Create;
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        // (None waits in the step: those that wait now wait already. Nothing to work out.)
        if !step.mailbox.event_changes.iter().any(|c| c.kind == Create) {
            return Vec::new();
        }
        let ahead = self.as_run_finds();
        let now: &Mailbox = &ahead;
        let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, now, self.interface_language);
        let there = |event: Id, account: Id| now.event(event).is_some_and(|e| e.origin.account == account);
        let new = back.event_changes.iter().filter(|c| c.kind == Create && !there(c.event, c.account));
        new.filter_map(|c| Some((c.account, Arc::clone(back.events.get(&c.event)?)))).collect()
    }

    /// The accounts on whose servers rules file mail, when undoing the last step (or redoing,
    /// `redo`) changes the rules and leaves such rules switched on (#566), as
    /// [`Session::undo_places`] reads a message.
    pub fn undo_rules_onto_server(&self, redo: bool) -> Vec<Id> {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Vec::new() };
        crate::agent::undo_rules_onto_another_server(self, &step.mailbox)
    }

    /// [`Session::undo_rules_onto_server`], and the names of those rules, quoted.
    pub(crate) fn undo_rules_onto_named(&self, redo: bool) -> (Vec<String>, Vec<Id>) {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return (Vec::new(), Vec::new()) };
        crate::agent::undo_rules_onto_named(self, &step.mailbox)
    }

    /// The contacts and the like of [`Session::undo_takes`]: things that go for good (they don't go
    /// to Deleted Items) and that the mailbox the undo makes lacks.
    pub fn undo_removed_items(&self, redo: bool) -> Vec<String> {
        self.undo_takes(redo).1
    }

    /// Whether undoing the last step (or redoing, `redo`) writes to people or puts mail or a rule
    /// on its way onto another account's server, which [`Session::undo_reverts`] asks as Send when
    /// the accounts it puts back don't come first: a yes to those covers this too, as it does a
    /// delete (#566).
    pub fn undo_sends(&self, redo: bool) -> bool {
        self.undo_sends_items(redo)
            || !self.undo_sends_mail(redo).is_empty()
            || !self.undo_places(redo).is_empty()
            || !self.undo_rules_onto_server(redo).is_empty()
            || !self.undo_reaches_servers(redo).is_empty()
    }

    /// What undoing the last step (or redoing, `redo`) puts into the Sent Items or the contacts an
    /// account's server keeps ([`crate::agent::kept`]), worked out as the undo itself does it, on
    /// a copy.
    pub(crate) fn undo_reaches_servers(&self, redo: bool) -> crate::agent::kept::Reached {
        let Some(step) = (if redo { self.redo.last() } else { self.history.last() }) else { return Default::default() };
        let (mut back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &self.mailbox, self.interface_language);
        crate::cmd::contacts_remote::after_undo(&mut back, &self.mailbox, &step.touched);
        crate::agent::kept::reached(&self.mailbox, &back)
    }

    /// Whether undoing the last step (or redoing, `redo`) needs Delete: it takes away contacts and
    /// the like, a draft (or puts back an earlier version of one), or another message, or has a
    /// category deleted in Outlook (#661).
    pub fn undo_deletes(&self, redo: bool) -> bool {
        if !self.undo_drafts(redo).is_empty() || !self.undo_deletes_categories(redo).is_empty() {
            return true;
        }
        let (taken, items) = self.undo_takes(redo);
        !taken.is_empty() || !items.is_empty()
    }

    /// The stacks as they were before an undo (`redo`: a redo) that failed (#767): what it pushed
    /// onto the other stack is taken off, and the step it took is put back on top of its own.
    fn put_back_step(&mut self, redo: bool, history: usize, redo_len: usize, step: Option<Undo>) {
        let (from, from_len, to, to_len) =
            if redo { (&mut self.redo, redo_len, &mut self.history, history) } else { (&mut self.history, history, &mut self.redo, redo_len) };
        to.truncate(to_len);
        if from.len() < from_len
            && let Some(step) = step
        {
            from.truncate(from_len.saturating_sub(1));
            from.push(step);
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(u) = self.history.pop() else { return false };
        self.steps_moved = self.steps_moved.wrapping_add(1);
        let cur = self.swap(u);
        self.redo.push(cur);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(u) = self.redo.pop() else { return false };
        self.steps_moved = self.steps_moved.wrapping_add(1);
        let cur = self.swap(u);
        self.history.push(cur);
        true
    }

    /// Do `f`, whose commands come to one thing: when it fails, the mailbox, what is selected and the
    /// steps to undo and redo are as before it. (Removing an account it added would leave no step at all,
    /// #2804.) Not for commands that tell a server something: that isn't taken back.
    pub fn all_or_nothing<T, E>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, E>) -> Result<T, E> {
        let before = (self.mailbox.clone(), self.sel.clone(), self.view.folder, self.history.clone(), self.redo.clone());
        let done = f(self);
        if done.is_err() {
            (self.mailbox, self.sel, self.view.folder, self.history, self.redo) = before;
            self.steps_moved = self.steps_moved.wrapping_add(1);
            self.mailbox_changed();
            self.counts_seen_now();
        }
        done
    }

    /// Another mailbox takes this one's place: while a command runs, which may yet be refused, its
    /// steps are put aside. (Those of the mailbox the command started with, should it do so twice.)
    fn put_steps_aside(&mut self) {
        if !self.in_command() || self.steps_aside.is_some() {
            return;
        }
        self.steps_aside = Some(Box::new(StepsAside {
            history: std::mem::take(&mut self.history),
            redo: std::mem::take(&mut self.redo),
            steps_moved: self.steps_moved,
            undo_send: self.undo_send,
            undo_send_step: self.undo_send_step,
            collapsed_groups: self.prefs.collapsed_groups.clone(),
        }));
    }

    /// A command is done: the steps it put aside with the mailbox go back with it when it failed
    /// (#3417). `outer`: those the command it ran inside had put aside before it, which may still
    /// fail and is handed these otherwise.
    fn settle_steps_aside(&mut self, outer: Option<Box<StepsAside>>, went_through: bool) {
        let aside = std::mem::replace(&mut self.steps_aside, outer);
        let Some(was) = aside else { return };
        if !went_through {
            self.history = was.history;
            self.redo = was.redo;
            // (The same steps, so the same count: what was asked or noted of them still holds.)
            self.steps_moved = was.steps_moved;
            self.undo_send = was.undo_send;
            self.undo_send_step = was.undo_send_step;
            self.prefs.collapsed_groups = was.collapsed_groups;
        } else if self.in_command() && self.steps_aside.is_none() {
            self.steps_aside = Some(was);
        }
    }

    // ---- commands ----

    /// Whether a command is running: one it runs itself is run inside it.
    pub(crate) fn in_command(&self) -> bool {
        self.swaps.is_some()
    }

    /// The keys the commands have now: what shows a key or acts on one asks it (#2833).
    pub fn key_set(&self) -> crate::keys::KeySet {
        self.key_set
    }

    /// Give the commands the keys of `set`. Nothing in MailCraft asks for another set than
    /// Outlook's yet.
    pub fn use_key_set(&mut self, set: crate::keys::KeySet) {
        self.key_set = set;
    }

    /// Whether a command exists and is enabled now.
    pub fn enabled(&self, id: &str) -> bool {
        self.registry.get(id).is_some_and(|s| (s.enabled)(self).is_none())
    }

    /// Run a command by id. A command that fails, or panics, leaves the mailbox as it was.
    ///
    /// A command that leaves a message being written with changes that aren't saved
    /// (`cmd::compose::saves_first`, #442) saves it to Drafts first, as a Save Draft step of its
    /// own; when the command then fails, that Save Draft step stays behind, and the draft with it.
    pub fn run(&mut self, id: &str, params: &Value) -> Result<Value, CmdError> {
        let out = self.run_on_message(id, params);
        self.counts_seen_now();
        out
    }

    /// The messages the cached counts stand for are the mailbox's as it is after a command,
    /// or none: never a map from before it, which would hold messages the command took away
    /// in memory (their content kept from a sweep) until the next count (#2594).
    ///
    /// Counts the command made of the mailbox it left (carried through its changes, or counted
    /// as it ran) stand for it as they are; those it left alone are brought in step with it.
    fn counts_seen_now(&mut self) {
        let seen = self.counts_seen.take();
        let key = (self.rev(), self.mailbox.messages.len());
        let made = self.counts_cache.as_ref().is_some_and(|(at, counts)| *at == key && !seen.as_ref().is_some_and(|seen| seen.of(counts)));
        if made || self.counts_caught_up(seen) {
            self.counts_seen_again();
        }
    }

    /// The messages whose original couldn't be read (#30) ask for it again at the next
    /// Send/Receive ([`Session::ask_original`]), keeping it named: asking takes nothing away, so
    /// a file unreadable for good (damaged, or not to be looked at) is asked for as one gone is.
    /// Outside the history: nothing the owner did.
    pub fn ask_for_lost_originals(&mut self) {
        let lost = self.lost_originals.get_mut().map(std::mem::take).unwrap_or_default();
        let mut changed = false;
        for id in lost {
            if self.mailbox.message(id).is_some_and(|m| m.original.as_ref().is_some_and(|o| !o.is_loaded())) {
                changed |= self.ask_original(id);
            }
        }
        if changed {
            // What it says of the message is saved, and what was worked out from it is due again.
            self.rev += 1;
            self.dirty = true;
        }
    }

    /// What the computer refused when the documents kept beside the mailbox (#209,
    /// [`crate::dav_raw`]) were let go of, found by the documents' thread after the command had
    /// answered: a line for each folder that stays, in the interface language, for a host to say
    /// where Send/Receive doesn't write. The first 32 folders and the
    /// ones past those are told apart, so that a host can name a few and count the rest.
    /// (Whether and when it is tried again is told in [`crate::dav_raw`].)
    #[cfg(not(target_arch = "wasm32"))]
    pub fn take_refused_documents(&mut self) -> RefusedDocuments {
        // Called every frame: nothing pending is an answer from memory alone.
        if !crate::dav_raw::any_refused() {
            return RefusedDocuments::default();
        }
        let Some(place) = self.mailbox_place() else { return RefusedDocuments::default() };
        let refused = crate::dav_raw::take_refused(&place);
        let lang = self.interface_language;
        let say = |folder: &std::path::Path| RefusedDocument {
            folder: folder.to_path_buf(),
            said: mailcraft_i18n::fmt(
                if crate::store::is_content_folder(folder) {
                    lang.t(
                        "{folder}, which holds the content of this mailbox's mail, is a link. MailCraft goes on saving there but removes nothing from it: what you delete stays in that folder. To have it tidied again, close MailCraft and move the folder itself to where the link is.",
                    )
                } else if crate::dav_raw::is_no_folder(folder) {
                    lang.t(
                        "{folder} is a link or a file where MailCraft keeps a folder of calendar and contacts documents, so nothing is read or kept there. Put a folder back in its place.",
                    )
                } else {
                    lang.t("The calendar and contacts documents in {folder} couldn't all be removed.")
                },
                &[("folder", &folder.display().to_string())],
            ),
        };
        RefusedDocuments {
            named: refused.folders.iter().map(|r| say(&r.folder)).collect(),
            more: refused.more.iter().map(|folder| say(folder)).collect(),
        }
    }

    /// Where the mailbox file is, in the one spelling its refusals are kept under
    /// ([`crate::dav_raw::place`]). Worked out once for each path the mailbox is kept at (when it
    /// is opened, created or saved elsewhere), then answered from memory: no file system call each
    /// frame, and a refusal recorded under it is found under it, whatever happens to the folder's
    /// permissions meanwhile (#3059 review). (The browser has no folders: there, the path as it is.)
    pub fn mailbox_place(&mut self) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        if let Some((of, place)) = &self.place
            && of == path
        {
            return Some(place.clone());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let place = crate::dav_raw::place(path);
        #[cfg(target_arch = "wasm32")]
        let place = path.clone();
        self.place = Some((path.clone(), place.clone()));
        Some(place)
    }

    /// "{n} more folders ... couldn't be removed", for a host that names only some
    /// ([`Session::take_refused_documents`]).
    pub fn refused_documents_more(&self, n: usize) -> String {
        let line = self.interface_language.tn(
            n as u64,
            "{n} more folder of such documents couldn't be removed.",
            "{n} more folders of such documents couldn't be removed.",
        );
        mailcraft_i18n::fmt(line, &[("n", &n.to_string())])
    }

    #[cfg(target_arch = "wasm32")]
    pub fn take_refused_documents(&mut self) -> RefusedDocuments {
        RefusedDocuments::default()
    }

    /// Ask for the original of message `id` (#30) again: from its server
    /// ([`crate::cmd::mail::check_again::lost`]), or from the copy it is being moved out of
    /// ([`crate::cmd::mail::check_again::ask_source`]). Whether it was asked for.
    fn ask_original(&mut self, id: Id) -> bool {
        // No room here for them when they last came: asked again once there is room for them.
        let kept = self.mailbox.messages.originals_size();
        let Some(m) = self.mailbox.message(id) else { return false };
        let kind = self.mailbox.account(m.account).map(|a| a.kind);
        let source = crate::cmd::mail::check_again::source_copy(&self.mailbox, id);
        let mut copy = Message::clone(m);
        if copy.original_no_room > 0 && kept.saturating_add(copy.original_no_room) <= mailcraft_model::MAX_ORIGINALS {
            copy.original_no_room = 0;
        }
        let asked = if source.is_some() {
            crate::cmd::mail::check_again::ask_source(source, &mut copy)
        } else {
            crate::cmd::mail::check_again::lost(kind, &mut copy)
        };
        if asked {
            self.put_message(id, copy);
        }
        asked
    }

    /// [`Session::run`] on the message being written that is current now.
    pub(crate) fn run_here(&mut self, id: &str, params: &Value) -> Result<Value, CmdError> {
        self.ask_for_lost_originals();
        // (Before the outermost command, as its own change: a command that only reads changes
        // nothing, and one run inside another would put them in its step, or let them go with
        // it when it fails.)
        if !self.in_command() {
            self.keep_found_certificates();
            self.read_opaque_again();
        }
        let reg = self.registry.clone();
        let Some(spec) = reg.get(id) else { return Err(CmdError::Unknown(id.to_string())) };
        // What came with a mailbox file goes by the owner's own doing, whichever button, menu, key,
        // question, script or agent it is that asks.
        if !self.by_owner.unwrap_or(self.agent.is_none()) && crate::cmd::from_file::asks_owner(self, id, params) {
            return Err(match &self.agent {
                Some(_) => CmdError::Failed(format!(
                    "`{id}` would let go of what came with the mailbox file, which only the owner does, by hand in the window: nothing was done"
                )),
                None => crate::cmd::fail("Only you can let this go, by hand in the window"),
            });
        }
        let sends_held = crate::cmd::from_file::sends_held(self, id, params);
        // Work Offline: nothing that would go to a server is asked for (a host, a script, an agent).
        if self.prefs.offline && crate::cmd::send_receive::ASKS_A_SERVER.contains(&id) {
            return Err(CmdError::Disabled(crate::cmd::send_receive::OFFLINE.to_string()));
        }
        if let Some(reason) = (spec.enabled)(self) {
            // A command that only lacks a selection still runs on what the caller names, and on
            // what it names wrongly, which the command refuses for what it is (#553).
            // (`group`: a group of the message list named by its heading, for the commands that
            // take one, #929.)
            let group = matches!(id, "view.collapseGroup" | "view.expandGroup") && params.get("group").is_some();
            let named = spec.selection && (group || ["id", "ids", "items", "message"].iter().any(|k| params.get(*k).is_some()));
            if !named {
                return Err(CmdError::Disabled(reason.to_string()));
            }
        }
        // A message being written isn't let go of with what isn't saved of it (#442): it goes to
        // Drafts first, in a step of its own, and a save that fails stops here.
        let mut copy_left = false;
        for unsaved in crate::cmd::compose::saves_first(self, id, params) {
            // (Nobody chose to keep it: one only the background saves had put in Drafts still is.)
            let was = std::mem::replace(&mut self.saving, Saving::Unasked);
            let saved = self.run("compose.saveDraft", &serde_json::json!({"compose": unsaved}));
            self.saving = was;
            copy_left |= saved?.get("clearCopyLeft").and_then(Value::as_bool) == Some(true);
        }
        // Undo and redo manage the history themselves; a save in the background is no step.
        let background = self.saving == Saving::Background;
        // A batch of a .pst import the window hands over (#815) is no step of its own, and no
        // copy of the mailbox is taken for it: the import is one step, kept when it ends
        // ([`crate::import_pst::finish`]), and a batch that fails takes itself out again.
        let staged = id == "file.importPst" && self.agent.is_none() && params.get("staged").and_then(Value::as_bool) == Some(true);
        // (Undo Send puts a message back to write: no step of the history may put it in the Outbox again, #950.)
        let history = spec.mutates && !matches!(id, "edit.undo" | "edit.redo" | "compose.undoSend") && !background && !staged;
        // The computer may have been carried to another zone since the last command: the
        // mailbox is put by that zone's clock first, and that is not this command's to undo.
        self.settle_zone();
        // A command that changes nothing of the mailbox (`CommandSpec::reads`: the view, a search,
        // the folder in view) has no copy of it taken: copying the map of a few hundred thousand
        // messages, comparing it afterwards and letting it go took longer than the command, at
        // every keystroke of a search. The guard against a panic can't put the mailbox back for
        // one, and needn't: it changes nothing of it (in tests that claim is checked against a
        // copy of its own, `claimed`, so that the tests run the path the program runs). An
        // agent's command is copied whatever it is: what it did is checked against the copy.
        let light = (spec.reads || staged) && self.agent.is_none();
        let before = if light { self.snapshot_light(spec.label) } else { self.snapshot(spec.label) };
        #[cfg(test)]
        let claimed = spec.reads.then(|| self.mailbox.clone());
        // What was counted of the mailbox is counted again after the command, and by a command
        // that changes the mailbox and then asks of its list ([`Session::folder_counts`]).
        // (Put aside, not thrown away: once the command is done they are brought in step with
        // what it changed, [`FolderCounts::apply`](crate::counts::FolderCounts::apply).)
        // (Undo and Redo bring the counts in step with what they put back themselves, [`Session::swap`].)
        let steps = matches!(id, "edit.undo" | "edit.redo");
        if steps {
            // A message put back as it was before its pictures were told is told again, and one
            // put back as it was before its header lines were lifted has them lifted again.
            self.drawn_checked.clear();
            self.lifted.clear();
        }
        let counts_aside = if spec.mutates && !steps { self.counts_cache.take() } else { None };
        // How many messages the command finds, beside the revision the counts are keyed by
        // ([`Session::counts_through`]); no copy of the mailbox is needed for it.
        let messages_at_run = self.mailbox.messages.len();

        // (The conversations are checked when next asked, and kept when it left them alone.)
        if spec.mutates {
            self.conversation_cache = None;
            self.threads_may_change();
        }
        let compose = self.compose.clone();
        let composing = self.composing.clone();
        let signature_edit = self.signature_edit.clone();
        let view = self.view.clone();
        let (path, dirty) = (self.path.clone(), self.dirty);
        let dav_outer = std::mem::take(&mut self.dav_aside);
        let waiting_read = self.waiting_read;
        // A wait whose mark goes into the last step done ([`Session::read_into_step`]), while it does.
        let wait_step = self.read_wait_step.filter(|(_, at)| *at == self.steps_moved);
        let list_before = self.list_of();
        // The counts as they stand before the command: only those are carried through read marks
        // alone ([`Session::keep_through_read_marks`]). Counts the command builds as it runs
        // (Undo shows what it selects again, and a conversation open in the list has that built)
        // are of the mailbox after the marks already.
        let counts_before = self.counts_cache.as_ref().map(|(_, counts)| counts.clone());
        // Undo and redo move a step from one stack to the other: a run that then fails (refused
        // for an agent, or a panic) puts the step back as it was, with the mailbox (#767).
        let stacks = matches!(id, "edit.undo" | "edit.redo").then(|| {
            let from = if id == "edit.redo" { &self.redo } else { &self.history };
            (self.history.len(), self.redo.len(), from.last().cloned())
        });
        let steps_outer = self.steps_aside.take();
        let run = spec.run;
        // Last-resort guard (never-crash): a panic in a command becomes an error and the state is restored.
        let outer = self.swaps.replace(Swaps::default());
        let rev_at_run = self.rev;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(self, params)));
        // Content the command brought in or let go of is in the state it started from too: it
        // is no change to undo, and a command that fails keeps it (and what is counted of it).
        let swaps = std::mem::replace(&mut self.swaps, outer).unwrap_or_default();
        let mut before = before;
        for swap in swaps.list.iter().filter(|_| !light) {
            if before.mailbox.messages.get(&swap.id).is_some_and(|m| Arc::ptr_eq(m, &swap.old)) {
                before.mailbox.messages.insert(swap.id, swap.new.clone());
            }
        }
        #[cfg(test)]
        let claimed = claimed.map(|mut claimed| {
            for swap in &swaps.list {
                if claimed.messages.get(&swap.id).is_some_and(|m| Arc::ptr_eq(m, &swap.old)) {
                    claimed.messages.insert(swap.id, swap.new.clone());
                }
            }
            claimed
        });
        // Checked whatever became of the command: a reading command that failed or panicked has
        // nothing put back on the light path, so it must have changed nothing on the way.
        #[cfg(test)]
        assert!(claimed.is_none_or(|claimed| self.mailbox == claimed), "`{id}` says it reads (`CommandSpec::reads`) but changed the mailbox");
        if let Some(outer) = &mut self.swaps {
            for swap in swaps.list {
                outer.push(swap);
            }
        }
        let result = match result {
            Ok(r) => r,
            Err(_) => {
                log::error!("command `{id}` panicked; the mailbox was restored");
                Err(failed!("{command} failed unexpectedly; nothing was changed", command = mailcraft_i18n::Arg::words(spec.label)))
            }
        };
        // (A message of a mailbox file that is sent leaves no step: a redo would send it again once it is
        // held again.)
        let ends_steps = std::mem::take(&mut self.ends_steps) || sends_held;
        // The message a selection opened is marked read now that the command is done; one that
        // failed marks nothing.
        let opened = self.opened.take().filter(|_| result.is_ok());
        let shown = self.shown.take().filter(|_| result.is_ok());
        // A step that selected it (the message a removal goes to, #2004) holds neither the mark
        // nor the header lines lifted: as after a click, its Undo leaves them (only the mark, of
        // a message the step changed too, whose lines are lifted again when next shown). Each
        // message as the command left it, to be put in the step's `before` as it is after them.
        let read_after: Vec<(Id, Arc<Message>)> = if history {
            opened.iter().chain(&shown).filter_map(|id| Some((*id, self.mailbox.messages.get(id)?.clone()))).collect()
        } else {
            Vec::new()
        };
        if let Some(opened) = opened {
            self.mark_opened_read(opened, light, if light { counts_before.clone() } else { None });
        }
        // (One first looked at here is looked at again if a refusal below puts back the mailbox.)
        let lifting = shown.filter(|id| !self.lifted.contains(id));
        if let Some(shown) = shown {
            self.lift_working_headers(shown, light);
        }
        // An agent's command that did more than it was allowed (mail into an Outbox, messages
        // gone for good, an appointment the owner is changing taken away) is undone, whatever
        // path it took there.
        let result = match (result, &self.agent) {
            (Ok(_), Some(_)) if let Some(taken) = self.owner_changing.iter().filter_map(|e| taken_from(&before.mailbox, &self.mailbox, *e)).max() => {
                Err(taken.refusal(id))
            }
            // What is written in the message the owner is writing is theirs until it is closed
            // (#494): an agent doesn't change it, nor empty it and save that over its draft (#577).
            (Ok(_), Some(_)) if changes_owners_message(compose.as_ref(), self.compose.as_ref()) => Err(CmdError::Failed(format!(
                "`{id}` would change the message the owner is writing, which is theirs until they close it; nothing was changed. Ask the owner to make the change, or to close the message first"
            ))),
            (Ok(_), Some(allow))
                if let Some(c) = crate::agent::overstep(id, &before.mailbox, &self.mailbox, compose.as_ref().and_then(|c| c.draft), allow) =>
            {
                Err(CmdError::Failed(crate::agent::needs_owner(id, c, false, "do more than an agent is allowed to; nothing was changed")))
            }
            // Or put mail among an account's sent mail on its server, or changed its contacts there.
            (Ok(_), Some(allow)) if let Some(c) = crate::agent::kept::overstep(id, &before.mailbox, &self.mailbox, allow) => {
                let what = "change the sent mail or the contacts an account's server keeps, and so the owner's other devices; nothing was changed";
                Err(CmdError::Failed(crate::agent::needs_owner(id, c, false, what)))
            }
            // A change to a contact on a contacts server that couldn't be sent is not made (#209).
            (Ok(_), _) if history && let Err(refused) = crate::cmd::dav_contacts_up::check(self, &before.mailbox) => Err(refused),
            (r, _) => r,
        };
        if result.is_ok() {
            crate::cmd::dav_contacts_up::choose_places(self);
        }
        // What an agent made of the contacts, or gave them an address of, isn't trusted for
        // pictures until the owner edits it (#891). Whatever the command, not only those that
        // change the mailbox: `file.open` with `data` doesn't, and brings the agent's own contacts.
        if result.is_ok() && self.agent.is_some() {
            crate::agent::mark_agent_contacts(&before.mailbox, &mut self.mailbox, matches!(id, "file.open" | "file.new"));
            // Nor are whom mail an agent put into Sent Items or the Outbox went to known to the
            // sender and send warnings.
            crate::sender_warnings::mark_agent_mail(&before.mailbox, &mut self.mailbox);
        }
        self.settle_steps_aside(steps_outer, result.is_ok());
        match &result {
            Ok(_) => {
                // Whatever put the caret there (a format, an account, a signature, an undo, an agent).
                if let Some(c) = self.compose.as_mut() {
                    c.keep_out_of_signature();
                }
                // A message being written that the owner (or a script of theirs) changed is theirs
                // until it is closed (#494); an agent's own changes don't make it the agent's.
                // (One put aside before and current again isn't changed by being so.)
                if self.agent.is_none()
                    && let Some(c) = self.compose.as_mut()
                    && c.dirty
                    && !c.owner_changed
                    && !composing.iter().any(|other| other.id == c.id)
                    && !compose.as_ref().is_some_and(|before| as_it_was(before, c))
                {
                    c.owner_changed = true;
                }
                // Taking a server's copy of a draft away is `delete`: what an agent not allowed that
                // changed is noted as it happens, and only Encrypt turned on by someone who may
                // takes the note back.
                let unallowed = self.agent.as_ref().is_some_and(|allow| !allow.contains(&crate::agent::Class::Delete));
                if let (Some(was), Some(c)) = (compose.as_ref(), self.compose.as_mut())
                    && was.id == c.id
                {
                    if unallowed {
                        c.agent_changed = c.agent_changed || (c.dirty && !as_it_was(was, c));
                    } else if id == "compose.encrypt" && was.encrypt != Some(true) && c.encrypt == Some(true) {
                        c.agent_changed = false;
                    }
                }
                // Another list (a folder, a tab, a search) keeps selected only what it shows (#485),
                // with every conversation closed (#503).
                if list_before != self.list_of() {
                    self.view.open.clear();
                    self.keep_shown();
                    // And no heading: coming back to the list it was made in doesn't find it again.
                    self.sel.heading = None;
                }
                // Another order leaves none either: sorted back as it was, it isn't found again.
                if view.order() != self.view.order() {
                    self.sel.heading = None;
                }
                // A message is picked as its conversation only while it is selected: let go of in
                // any way (another folder, a search), it isn't when it is picked again (#503).
                if !self.sel.whole.is_empty() {
                    let messages: HashSet<Id> = self.sel.messages.iter().copied().collect();
                    self.sel.whole.retain(|id| messages.contains(id));
                }
                // The working hours of an account just removed go with it (#325): here, once
                // nothing can turn the removal back, as preferences aren't put back with the mailbox.
                if wipes_history(id) {
                    crate::cmd::calendar_settings::forget_gone_hours(self);
                    self.forget_gone_groups();
                }
                if staged {
                    self.rev += 1;
                    self.dirty = true;
                }
                if !light && self.mailbox != before.mailbox {
                    // The messages the command changed, once: the chunks of the map it left
                    // alone aren't looked into ([`mailcraft_model::Messages::changes`]).
                    let changes: Vec<(Id, Option<Arc<Message>>, Option<Arc<Message>>)> =
                        self.mailbox.messages.changes(&before.mailbox.messages).into_iter().map(|(id, a, b)| (id, a.cloned(), b.cloned())).collect();
                    // Mail that went for good by the owner's word, not a server's, nor to make room on
                    // a device (those wait their time), nor a draft that was sent or saved anew: the
                    // mailbox file keeps nothing of it.
                    #[cfg(not(target_arch = "wasm32"))]
                    if !id.starts_with("sync.")
                        && id != "account.trimDevice"
                        && changes.iter().any(|(_, was, is)| {
                            is.is_none()
                                && was.as_ref().is_some_and(|m| !m.draft || !matches!(id, "compose.send" | "compose.sendLater" | "compose.saveDraft"))
                        })
                        && let Some(kept) = self.path.as_deref().filter(|kept| path.as_deref() == Some(*kept))
                    {
                        crate::store::write_whole_when_saved(kept);
                    }
                    self.hold_replaced(&changes);
                    self.hold_set_aside(&before.mailbox.gone_with_folders);
                    // One an older build read whose bytes it came as just arrived (Check Again,
                    // a move's source copy) is read again at the next command.
                    self.note_to_read_again(changes.iter().map(|(id, _, _)| *id));
                    // Read marks alone: the list and the counts stand, put right ([`Session::list_stands`]).
                    let read_marks = self.list_stands(&before.mailbox, &changes);
                    let rev_before = self.rev;
                    // An Undo or Redo moved the revision on itself once it put the other version
                    // in place, and nothing has changed since: what it built and counted for that
                    // revision (the list it showed what it selects in) stands.
                    if !(steps && self.rev != rev_at_run) {
                        self.rev += 1;
                    }
                    // The counts that stood before the command, while nothing counted again as it ran.
                    let stood = counts_before.as_ref().map(Arc::as_ptr);
                    if let Some(read) = &read_marks {
                        self.keep_through_read_marks(read, rev_before, counts_before, true);
                    } else {
                        drop(counts_before);
                    }
                    self.counts_through(&changes, (rev_before, messages_at_run), stood, counts_aside);
                    if history && (wipes_history(id) || ends_steps || dav_changed(&before.mailbox, &self.mailbox)) {
                        // The mail is gone from this computer (#177): no step brings it back,
                        // and none holds its content on disk. (Or a server's calendars and
                        // contacts came or went, [`dav_changed`], or an answer to a meeting took the
                        // place of another.)
                        self.dirty = true;
                        self.history.clear();
                        self.redo.clear();
                        self.steps_moved = self.steps_moved.wrapping_add(1);
                    } else if history {
                        self.dirty = true;
                        let mut before = before;
                        // One the command itself left alone goes in as it is now. One it changed too
                        // (moved along with the message removed, and still listed where the
                        // selection fell) keeps the step's change, with the read mark as it is now
                        // unless the command changed that mark itself.
                        for (id, left) in &read_after {
                            let (Some(was), Some(now)) = (before.mailbox.messages.get(id), self.mailbox.messages.get(id).cloned()) else { continue };
                            if Arc::ptr_eq(was, left) {
                                before.mailbox.messages.insert(*id, now);
                            } else if was.read == left.read && was.read != now.read {
                                let mut marked = Message::clone(was);
                                marked.read = now.read;
                                let marked = Arc::new(marked);
                                // (Kept from the sweep, as [`Session::read_into_step`] keeps its copy.)
                                self.hold([&marked]);
                                before.mailbox.messages.insert(*id, marked);
                            }
                        }
                        before.touched = crate::undo::touched(&before.mailbox, &self.mailbox);
                        before.mail = before.mailbox.messages != self.mailbox.messages || before.mailbox.folders != self.mailbox.folders;
                        self.history.push(before);
                        self.steps_moved = self.steps_moved.wrapping_add(1);
                        if self.history.len() > MAX_HISTORY {
                            self.history.remove(0);
                        }
                        self.redo.clear();
                        // A wait the command started (the message a removal went to, #2004) has
                        // its mark go into this step while it is the last one done.
                        if self.waiting_read != waiting_read
                            && let Some((_, wait)) = self.waiting_read
                        {
                            self.read_wait_step = Some((wait, self.steps_moved));
                        }
                    } else if background {
                        // Not to undo, but to keep: the file is written.
                        self.dirty = true;
                    }
                } else if self.counts_cache.is_none() {
                    // Nothing changed: what was put aside stands.
                    self.counts_cache = counts_aside;
                }
                self.normalize();
            }
            Err(_) => {
                if !light {
                    if self.mailbox != before.mailbox {
                        self.rev += 1;
                    }
                    self.mailbox = before.mailbox;
                    // The message shown, put back from before its header lines were lifted
                    // (#1751; the message a removal went to, #2004), has them lifted when next shown.
                    if let Some(id) = lifting {
                        self.lifted.remove(&id);
                    }
                }
                // A list built for what the command kept may lack what was kept before it (#428).
                if self.sel.stays != before.sel.stays {
                    self.list_cache = None;
                }
                self.sel = before.sel;
                // The message selected waits File › Options' seconds as it did: what the command
                // did to the wait goes with the selection it made (an Undo refused after it ran
                // had ended it, the message a removal went to had started one, #2004).
                self.waiting_read = waiting_read;
                if let Some((history, redo, step)) = stacks {
                    self.put_back_step(id == "edit.redo", history, redo, step);
                    // That step is the last one done again, though the count moved on with the
                    // Undo or Redo: the wait put back has its mark go into it still (#2004).
                    if let Some((wait, _)) = wait_step {
                        self.read_wait_step = Some((wait, self.steps_moved));
                    }
                }
                self.compose = compose;
                self.composing = composing;
                self.signature_edit = signature_edit;
                self.view = view;
                // The mailbox put back is kept in its own file, and has the changes it had that
                // aren't saved yet: File › Open had put another's in their place. (Its calendar
                // servers' documents are looked for beside that file, #3411.)
                self.path = path;
                self.dirty |= dirty;
                // While a group is collapsed, what is read is known from the list's rows
                // ([`Session::reading`]): built again here, as `normalize` does after a command
                // that goes through, so that the next command finds the message selected.
                if self.folds_now() {
                    self.groups_changed();
                }
            }
        }
        self.settle_dav_aside(dav_outer, result.is_ok());
        // The save made first kept a server's copy: the command that saved it says so too.
        let mut result = result;
        if copy_left
            && let Ok(answer) = &mut result
            && let Some(map) = answer.as_object_mut()
        {
            map.insert("clearCopyLeft".into(), Value::Bool(true));
        }
        result
    }
}

/// How an agent's command would take an item the owner is changing from under them
/// ([`taken_from`]): the worse of two is what its refusal says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Taken {
    /// An appointment that stays, but moved: its times or its calendar.
    Moved,
    /// A series with a day cancelled, or moved out of it as an appointment of its own.
    Days,
    /// Gone from the mailbox.
    Gone,
}

impl Taken {
    /// The refusal of the agent's command `id`, in words that say what it would have done: "take
    /// away" only for what would really go, and a move and a day taken out of a series each in
    /// words of its own.
    fn refusal(self, id: &str) -> CmdError {
        match self {
            Taken::Gone => CmdError::Failed(format!(
                "`{id}` would take away an appointment, a contact or a task the owner is changing in the window and hasn't saved, and the owner wasn't asked about that; nothing was changed. Try again once the owner has saved or closed it"
            )),
            Taken::Moved => failed!(
                "`{id}` would move an appointment that is open with changes the owner hasn't saved (to another time or another calendar), and the owner wasn't asked about that; nothing was changed. Try again once the owner has saved or closed its window",
                id
            ),
            Taken::Days => failed!(
                "`{id}` would change which days a series has (cancel one of them, or move one out of it as an appointment of its own) while that series is open with changes the owner hasn't saved, and the owner wasn't asked about that; nothing was changed. Try again once the owner has saved or closed its window",
                id
            ),
        }
    }
}

/// Whether the event, contact or task `item` that `before` has is taken from under the owner in
/// `after`, and how: gone, or, for an event, with a day cancelled or moved out of its series, or
/// moved (its times or its calendar). `None` when it is as it was there.
fn taken_from(before: &Mailbox, after: &Mailbox, item: Id) -> Option<Taken> {
    let there = |m: &Mailbox| m.event(item).is_some() || m.contact(item).is_some() || m.task(item).is_some();
    if there(before) && !there(after) {
        return Some(Taken::Gone);
    }
    // Cancelling or moving a day leaves its series present, but still changes the item being
    // edited. Protect the whole series conservatively while any of it is unsaved.
    match (before.event(item), after.event(item)) {
        (Some(was), Some(now)) => {
            let skipped: HashSet<Date> = was.exceptions.iter().copied().collect();
            // (Both at once is said as the worse of the two, as for two items.)
            if now.exceptions.iter().any(|day| !skipped.contains(day)) {
                return Some(Taken::Days);
            }
            let moved = was.start != now.start || was.end != now.end || was.calendar != now.calendar;
            moved.then_some(Taken::Moved)
        }
        _ => None,
    }
}

/// Whether the message being written is `before` but for where the cursor is (#494): moving it,
/// or selecting, isn't writing in it.
fn as_it_was(before: &Compose, now: &Compose) -> bool {
    let at = now.body.selection();
    let mut moved = before.clone();
    moved.body.select(at.anchor, at.head).is_ok() && moved == *now
}

/// Whether `now` is the message the owner was writing in `before` (#494), still open, with what
/// is written in it changed: its text, its recipients, its attachments, anything but where the
/// cursor is, whether it is saved and the draft it was saved as (#577). A message put in its
/// place (which the owner was asked about) is nobody's yet, so it isn't.
fn changes_owners_message(before: Option<&Compose>, now: Option<&Compose>) -> bool {
    let (Some(before), Some(now)) = (before, now) else { return false };
    // Another one current now (the one before was closed, or put aside) isn't that one changed.
    if before.id != now.id || !before.owner_changed || !now.owner_changed {
        return false;
    }
    let mut saved = before.clone();
    (saved.dirty, saved.draft, saved.autosaved, saved.begun) = (now.dirty, now.draft, now.autosaved, now.begun);
    // (What a save kept of it, and of a copy a server had, is the save's, not the owner's edit.)
    (saved.draft_sealed, saved.clear_copy_deleted) = (now.draft_sealed, now.clear_copy_deleted);
    (saved.names_left_out, saved.earlier_draft) = (now.names_left_out, now.earlier_draft);
    saved != *now && !as_it_was(&saved, now)
}

/// Commands that remove what is kept of an account on this computer (#177): they leave nothing
/// to undo, as the content they remove would have to stay on disk for it.
fn wipes_history(id: &str) -> bool {
    matches!(id, "account.remove" | "account.removeSharedMailbox")
}

/// Whether an account was given a calendar or contacts server, another one, another name to sign in
/// to it under (its address is one, without a user name), or none (#209). No
/// step is undone past that: its settings would come back without what was read from it, or go
/// and leave that behind, and the next read would make it all a second time.
fn dav_changed(before: &Mailbox, now: &Mailbox) -> bool {
    before.accounts.iter().filter(|a| a.may_have_dav()).any(|was| {
        let Some(is) = now.account(was.id) else { return false };
        match (&was.dav, &is.dav) {
            (None, None) => false,
            (Some(a), Some(b)) => a.is_another_place(&was.email, b, &is.email) || was.contacts_in_dav() != is.contacts_in_dav(),
            _ => true,
        }
    })
}

/// Whether an attachment is a calendar part (an invitation, an answer to one).
pub(crate) fn is_calendar_part(a: &Attachment) -> bool {
    a.is_calendar()
}

/// A calendar part small enough to be read ([`MAX_CALENDAR_PART`]), by its size before it is
/// brought in.
pub(crate) fn is_readable_calendar_part(a: &Attachment) -> bool {
    is_calendar_part(a) && a.size() <= MAX_CALENDAR_PART
}

/// Whether an `<img>` of the HTML whose ids are `ids` asks for `a` (`cid:`,
/// [`mailcraft_model::shown`]): a part to bring in with the body. Whether it is a picture is told
/// by its bytes once they are here.
fn shown_in(ids: &ShownIds, a: &Attachment) -> bool {
    ids.may_show(&a.content_id)
}

/// Bring the body of `m` and the attachments `pick` chooses into it, through `fetch`. Stops at
/// the first part that can't be read, with the message changed as far as it got.
fn loaded_into(m: &mut Message, fetch: impl Fn(Part) -> Result<Arc<Vec<u8>>, CmdError>, pick: &impl Fn(&Attachment) -> bool) -> Result<(), CmdError> {
    if m.body_is_kept()
        && let Some(kept) = m.kept.as_deref().copied()
    {
        let text = kept.text.filter(|_| m.body.text.is_empty()).map(|_| fetch(Part::Text)).transpose()?;
        let html = kept.html.filter(|_| m.body.html.is_none()).map(|_| fetch(Part::Html)).transpose()?;
        // A hidden text that can't be read is no hidden text; it never stops the body.
        let hidden = kept.hidden.filter(|_| m.hidden_text.is_empty()).and_then(|_| fetch(Part::Hidden).ok());
        if let Some(hidden) = hidden {
            m.hidden_text = text_of(&hidden);
        }
        if let Some(text) = text {
            m.body.text = text_of(&text);
        }
        if let Some(html) = html {
            m.body.html = Some(text_of(&html));
        }
        m.kept = None;
    }
    for i in 0..m.attachments.len() {
        let Some(a) = m.attachments.get(i) else { break };
        if a.is_loaded() || !pick(a) {
            continue;
        }
        let bytes = fetch(Part::Attachment(i))?;
        if let Some(a) = m.attachments.get_mut(i) {
            a.data = bytes;
            a.kept = None;
            a.kept_meeting = None;
        }
    }
    Ok(())
}

/// How many bytes of a message's body and attachments are in memory.
fn in_memory(m: &Message) -> u64 {
    let body = m.body.text.len().saturating_add(m.body.html.as_ref().map_or(0, String::len)).saturating_add(m.hidden_text.len());
    let original = m.original.as_ref().map_or(0, |o| o.data.len() as u64);
    m.attachments.iter().fold((body as u64).saturating_add(original), |n, a| n.saturating_add(a.data.len() as u64))
}

/// Whether message `m` holds in memory content that a save keeps outside the mailbox file (a
/// body or a file of more than [`crate::store::INLINE_MAX`] bytes, an original), and so may go
/// back to naming it ([`Session::let_go_of_content`]).
#[cfg(not(target_arch = "wasm32"))]
fn may_go(m: &Message) -> bool {
    let out = |n: usize| n > crate::store::INLINE_MAX;
    out(m.body.text.len())
        || m.body.html.as_ref().is_some_and(|h| out(h.len()))
        || out(m.hidden_text.len())
        || m.attachments.iter().any(|a| out(a.data.len()))
        || m.original.as_ref().is_some_and(|o| !o.data.is_empty())
}

/// A body an opening for a window left on disk though the memory budget holds it, to be read
/// once the window shows (`store::bodies_later`, #519): its text and HTML as the message names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BodyLater {
    pub id: Id,
    pub text: Option<ContentRef>,
    pub html: Option<ContentRef>,
    pub hidden: Option<ContentRef>,
}

/// A [`BodyLater`] read: each part with its bytes, or left out when it couldn't be read
/// ([`Session::take_bodies`]).
#[derive(Clone, Debug, Default)]
pub struct BodyRead {
    pub id: Id,
    pub text: Option<(ContentRef, Vec<u8>)>,
    pub html: Option<(ContentRef, Vec<u8>)>,
    pub hidden: Option<(ContentRef, Vec<u8>)>,
}

/// The content files an opening for a window left unlooked for, looked for once it shows
/// (`store::check_parts`, #519): how many parts are missing (a file named by two parts counts
/// twice), and which files; and which of those are surely gone (the content folder is there and
/// whole, and the file isn't), for their messages to be fetched again (#3100).
#[derive(Clone, Debug, Default)]
pub struct Missing {
    pub count: usize,
    pub refs: Vec<ContentRef>,
    pub gone: Vec<ContentRef>,
}

/// Bytes as the text they hold; what isn't UTF-8 is read as well as it can be.
fn text_of(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

/// Why a message moved elsewhere waits for the bytes it came as (#30): what it is told for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Held {
    /// They are asked for from the copy it came from.
    Asked,
    /// That copy's server didn't give them (refused too often, or too large to take).
    NotGiven,
    /// They came, and there was no room for them here.
    NoRoom,
}

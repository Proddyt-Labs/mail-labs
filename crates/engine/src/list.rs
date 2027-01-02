// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The message list: which messages show for the folder, filter and search in view, in what
//! order, under which group headings.

use std::collections::{BTreeSet, HashMap, HashSet};

use mailcraft_model::search::{Query, Read};
use mailcraft_model::shown::ShownBudget;
use mailcraft_model::{FlagStatus, FolderKind, Id, Importance, Message, SearchFavorite, ThreadIndex, ThreadKey};
use mailcraft_time::{Date, DateGroup, Timestamp};
use serde::Serialize;

use crate::{Filter, Scope, Session, SortBy, SortKey};

/// One row of the message list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Row {
    /// The message the row shows (the newest of its conversation).
    pub id: Id,
    /// Every message the row stands for, newest first (just `id` outside conversation view, and
    /// for a message listed under its open conversation): those of its conversation the list
    /// shows, which Delete and Move take with it (#485, #503).
    pub members: Vec<Id>,
    /// In conversation view, the messages of its conversation in the account's other folders (a
    /// reply in Sent Items), newest first (#503): counted with `members` and listed under the row
    /// when it is open, but not what the row stands for, as in Outlook.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<Id>,
    pub unread: usize,
    /// The group heading above this row, when it starts a group (`Today`, `Last Week`).
    pub group: Option<String>,
    /// How that group is kept when it is collapsed ([`crate::Prefs::group_key`]): its kind and
    /// its heading, so that two groups of the same heading are two groups (#2289).
    #[serde(skip)]
    pub group_key: Option<String>,
    /// Whether the heading is one of the owner's categories (to be drawn as spelt, never
    /// translated) and not a date, importance or one of the program's own (`Pinned`, no category).
    pub category: bool,
    /// Which of the message's rows this is: arranged by categories, a message filed under two
    /// categories is listed under each, as Outlook lists it, and the second row is copy 1. Under
    /// an open conversation, the newest message's own row is copy 1 too: copy 0 is the
    /// conversation's row.
    pub copy: u16,
    /// For a message listed under its open conversation (#503): the message the conversation's
    /// row shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub under: Option<Id>,
    /// For a conversation's row: it is open, and its messages are listed under it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    /// For a group the owner collapsed (#929): this row stands for the whole group, shown as its
    /// heading alone, and this is how many rows of the list it stands for, as [`listed`] counts
    /// them, so that the list's count doesn't change when a group collapses. `members` are all of
    /// the group's messages, so that the heading can say how many and the list can tell what the
    /// group hides; a conversation's messages in other folders are its row's `others` and are
    /// counted no more here than they are in the list. The row itself is the switch that expands the group again and stands for no
    /// message, its own included: no command acts on it ([`Session::acting_on`]), and nothing
    /// the group hides stays selected ([`Session::drop_folded_selection`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folded: Option<usize>,
}

impl Row {
    /// The row of one message, `copy` of its rows.
    pub(crate) fn of(m: &Message, copy: u16) -> Row {
        Row {
            id: m.id,
            members: vec![m.id],
            others: Vec::new(),
            unread: usize::from(!m.read),
            group: None,
            group_key: None,
            category: false,
            copy,
            under: None,
            open: false,
            folded: None,
        }
    }

    /// How many messages the row's conversation has: what its count says, and what is listed
    /// under it when it is open (#503).
    pub fn size(&self) -> usize {
        self.members.len().saturating_add(self.others.len())
    }

    /// Whether it is the row of a conversation of more than one message, which opens.
    pub fn conversation(&self) -> bool {
        self.under.is_none() && self.size() > 1
    }
}

/// When a message counts as having arrived: its received time, or its date when it has none.
pub fn when(m: &Message) -> Timestamp {
    if m.received != 0 { m.received } else { m.date }
}

/// The first words of a message on one line, at most `max_chars` characters (and `…` when there
/// is more): what a message list shows under the subject.
///
/// It is what the message says to someone reading it: taken from the HTML when there is HTML
/// (the opening line a sender hid for message lists included), otherwise from the text, with
/// markup, character references, invisible padding, rules, quoted text and web addresses left out
/// ([`mailcraft_html::preview`], [`mailcraft_html::text_preview`]). It is worked out from the
/// message each time and stored nowhere, so it costs a short read of the body's first words: a
/// list that draws the same rows again and again keeps what it was given.
///
/// None while its HTML is kept outside memory ([`Message::html_kept`]), never its text part's
/// words in its place: [`row_preview`] brings the body in first.
pub fn preview(m: &Message, max_chars: usize) -> String {
    if m.html_kept() {
        return String::new();
    }
    let Some(html) = m.body.html.as_deref() else { return mailcraft_html::text_preview(&m.body.text, max_chars) };
    let said = mailcraft_html::preview(html, max_chars);
    // HTML without a word: its text part, when that is what the reading pane shows (not beside a
    // picture the pane shows instead, `Message::shown_text`). A row asks of every message it
    // shows, so not of one whose HTML costs more than PREVIEW_WORK to read and that isn't
    // remembered: no line rather than one the pane may not show.
    let text_shown = || m.shown_within(&mut ShownBudget::of(PREVIEW_WORK)).is_some_and(|shown| matches!(shown.text, std::borrow::Cow::Borrowed(_)));
    if said.is_empty() && text_shown() { mailcraft_html::text_preview(&m.body.text, max_chars) } else { said }
}

/// Most HTML read for a row's preview to learn whether the pane shows the text part ([`preview`]):
/// bytes, each look counting once (a body of up to 64 KB, read in a few dozen milliseconds in the
/// most looks a message can have; HTML that big without a word is rare).
// lean: such a body gets no line; read it for the row in the background if one is ever missed.
const PREVIEW_WORK: u64 = 64 << 10;

/// Most bytes of a body kept outside memory that are read for a row's preview ([`row_preview`]),
/// its text, HTML and hidden words together.
pub const MAX_PREVIEW_READ: u64 = 256 * 1024;

/// [`preview`] of `m` with its body brought in from where it is kept outside memory, when it is
/// (without changing the mailbox): what a row, an agent's `snippet` and a to-do made from it say.
/// Empty when the body is over [`MAX_PREVIEW_READ`] or can't be read.
pub fn row_preview(s: &crate::Session, m: &Message, max_chars: usize) -> String {
    if !m.body_is_kept() {
        return preview(m, max_chars);
    }
    if m.kept.as_deref().is_some_and(|k| k.len() > MAX_PREVIEW_READ) {
        return String::new();
    }
    s.loaded_message_where(m.id, |_| false).map(|loaded| preview(&loaded, max_chars)).unwrap_or_default()
}

/// The first words of what the reading pane shows of `m` in every look ([`Message::shown_text`]),
/// on one line, its body brought in first as for [`row_preview`] (and empty as it is): for what is
/// kept or given away as the message's words (an agent's `snippet`, a to-do's notes, the preview
/// a message let go of keeps). Unlike a row's line, never what the sender hid for message lists,
/// nor what one pane width or theme hides.
pub fn shown_preview(s: &crate::Session, m: &Message, max_chars: usize) -> String {
    shown_preview_within(s, m, max_chars, &mut ShownBudget::of(u64::MAX)).unwrap_or_default()
}

/// [`shown_preview`] within `budget` (a list of many messages, `mail.list`): the bytes of a body
/// brought in count too. `None` when it didn't fit: no words, never the text part instead.
pub fn shown_preview_within(s: &crate::Session, m: &Message, max_chars: usize, budget: &mut ShownBudget<'_>) -> Option<String> {
    let of = |m: &Message, budget: &mut ShownBudget<'_>| m.shown_within(budget).map(|shown| mailcraft_html::text_preview(&shown.text, max_chars));
    if !m.body_is_kept() {
        return of(m, budget);
    }
    let bytes = m.kept.as_deref().map_or(0, |k| k.len());
    if bytes > MAX_PREVIEW_READ {
        return Some(String::new());
    }
    if bytes > budget.work {
        return None;
    }
    budget.work -= bytes;
    match s.loaded_message_where(m.id, |_| false) {
        Ok(loaded) => of(&loaded, budget),
        Err(_) => Some(String::new()),
    }
}

/// A row's heading, compared with the last row's as it is: the words of a date's are written
/// only for the rows a heading starts at (two date groups never have the same words).
#[derive(PartialEq)]
/// Pinned is the program's own group, never joined to a sender or subject that is also called
/// "Pinned" (#1318).
enum Heading {
    Date(DateGroup),
    Pinned,
    Words(String),
}

impl Heading {
    fn label(&self) -> String {
        match self {
            Heading::Date(d) => d.heading(),
            Heading::Pinned => "Pinned".into(),
            Heading::Words(w) => w.clone(),
        }
    }

    /// How the group is kept when it is collapsed (#2289): the program's own Pinned group and
    /// the date groups by their kind, the others by the arrangement that made them.
    fn key(&self, sort: SortBy) -> String {
        let kind = match self {
            Heading::Date(_) => "date",
            Heading::Pinned => "pinned",
            Heading::Words(_) => sort.group_kind(),
        };
        crate::Prefs::group_key(kind, &self.label())
    }
}

/// The group message `id` is under, as the list in view keeps it when it is collapsed
/// ([`crate::Prefs::group_key`]), or nothing where that message is in no group (#929): arranged
/// by subject or by size the rows after Pinned have no heading of their own, and the heading
/// above them is another group's. This is the message's own group; a row listed under an open
/// conversation is shown under that conversation's instead, which is the caller's to resolve.
pub(crate) fn group_of(s: &Session, id: Id) -> Option<String> {
    let m = s.mailbox.message(id)?;
    heading(s, m, s.today()).map(|h| h.key(s.view.sort))
}

/// The group `row` of `rows` is shown in, as it is kept when it is collapsed ([`group_of`]): a row
/// under an open conversation in that conversation's, and a conversation any of whose messages
/// came back (#949) in Pinned, whatever its newest is.
pub(crate) fn group_of_row(s: &Session, rows: &[Row], row: &Row) -> Option<String> {
    let head = row.under.map_or(Some(row), |top| rows.iter().find(|r| r.under.is_none() && r.id == top));
    if s.view.sort == SortBy::Date && head.is_some_and(|r| came_back(s, r)) {
        return Some(Heading::Pinned.key(SortBy::Date));
    }
    group_of(s, row.under.unwrap_or(row.id))
}

/// Whether any message `row` stands for is snoozed mail that came back and hasn't been read.
fn came_back(s: &Session, row: &Row) -> bool {
    row.members.iter().any(|id| s.mailbox.message(*id).is_some_and(|m| m.came_back()))
}

/// Whether a list sorted by `sort` first has `m` on top, under Pinned: pinned mail, and in a
/// date-sorted list snoozed mail that came back and hasn't been read (#949).
fn on_top(m: &Message, sort: SortBy) -> bool {
    m.pinned || (sort == SortBy::Date && m.came_back())
}

fn heading(s: &Session, m: &Message, today: Date) -> Option<Heading> {
    match s.view.sort {
        sort if on_top(m, sort) => Some(Heading::Pinned),
        SortBy::Date => Some(Heading::Date(date_group(s, m, today))),
        _ => group_label(s, m).map(Heading::Words),
    }
}

/// [`heading`] for each row of a list in turn: the zone found once, and the date group of the
/// day before kept, which the next message of a list sorted by date mostly falls on too (#2594:
/// the headings of a large folder's list took most of the time it took to build).
struct Headings<'a, F: Fn(Timestamp) -> i32> {
    s: &'a Session,
    today: Date,
    offsets: F,
    last: Option<(Date, DateGroup)>,
}

impl<F: Fn(Timestamp) -> i32> Headings<'_, F> {
    fn of(&mut self, m: &Message) -> Option<Heading> {
        let s = self.s;
        match s.view.sort {
            sort if on_top(m, sort) => Some(Heading::Pinned),
            SortBy::Date => {
                let at = when(m);
                let day = mailcraft_time::DateTime::from_timestamp(at, (self.offsets)(at)).date;
                if let Some((was, group)) = self.last
                    && was == day
                {
                    return Some(Heading::Date(group));
                }
                let group = date_group_of(s, day, self.today);
                self.last = Some((day, group));
                Some(Heading::Date(group))
            }
            _ => group_label(s, m).map(Heading::Words),
        }
    }
}

/// The date group of `m` seen from `today`: with older mail by month and year when the owner
/// chose that (#929).
fn date_group(s: &Session, m: &Message, today: Date) -> DateGroup {
    date_group_of(s, s.local(when(m)).date, today)
}

/// The date group of `day` seen from `today` ([`date_group`]).
fn date_group_of(s: &Session, day: Date, today: Date) -> DateGroup {
    if s.prefs.older_by_month { DateGroup::of_by_month(day, today, s.prefs.week_start) } else { DateGroup::of(day, today, s.prefs.week_start) }
}

fn group_label(s: &Session, m: &Message) -> Option<String> {
    if m.pinned {
        return Some("Pinned".into());
    }
    match s.view.sort {
        SortBy::Date => Some(date_group(s, m, s.today()).heading()),
        // In Sent Items, Drafts and the Outbox, who the mail is to, as it is sorted.
        SortBy::From => Some(crate::columns::person(&s.mailbox, m)),
        SortBy::Importance => Some(
            match m.importance {
                Importance::High => "High",
                Importance::Normal => "Normal",
                Importance::Low => "Low",
            }
            .to_string(),
        ),
        // Each row of a message arranged by categories has a heading of its own (`by_category`).
        SortBy::Categories => None,
        SortBy::Subject | SortBy::Size | SortBy::Attachments | SortBy::Flag | SortBy::Read => None,
    }
}

/// The heading of the things that have no category, in a list arranged by categories.
pub const NO_CATEGORY: &str = "No category";

/// How a category name is compared: Unicode lower case, for sorting, for telling two spellings
/// apart and for its heading alike.
pub fn fold(name: &str) -> String {
    name.to_lowercase()
}

/// One spelling for each category name however it was written, by its [`fold`]: the lists of the
/// accounts of `items`, each given by its account, first, then the mailbox's other lists, then the
/// first spelling met among the items' categories. One map per list build, so no name is searched
/// for item by item.
pub fn category_spellings<'a>(s: &'a Session, items: impl IntoIterator<Item = (Id, &'a [String])>) -> HashMap<String, &'a str> {
    let items: Vec<(Id, &[String])> = items.into_iter().collect();
    let accounts: BTreeSet<Id> = items.iter().map(|(account, _)| *account).collect();
    let mut spelling: HashMap<String, &str> = HashMap::new();
    for k in accounts.iter().flat_map(|account| s.mailbox.categories_of(*account)).chain(s.mailbox.all_categories()) {
        spelling.entry(fold(&k.name)).or_insert(k.name.as_str());
    }
    for (_, categories) in items {
        for c in categories.iter().map(|c| c.trim()).filter(|c| !c.is_empty()) {
            spelling.entry(fold(c)).or_insert(c);
        }
    }
    spelling
}

/// An item's categories one by one, A to Z, each once whatever capitals it was given in (folded
/// names, see [`fold`]): the headings an item arranged by categories is listed under.
pub fn category_names(categories: &[String]) -> Vec<String> {
    let mut names: Vec<String> = categories.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).map(fold).collect();
    names.sort();
    names.dedup();
    names
}

fn flag_order(flag: FlagStatus) -> u8 {
    match flag {
        FlagStatus::None => 0,
        FlagStatus::Complete => 1,
        FlagStatus::Flagged => 2,
    }
}

/// The rows of the list in view, for a caller that can't fill the session's own
/// ([`Session::rows`]): [`rows_within`] without the count of what its search couldn't say of.
pub fn rows(s: &Session) -> Vec<Row> {
    rows_within(s).0
}

/// Which messages the list looks at: those of the folder in view; for a search of its
/// subfolders, those of the folder and every folder under it; for a search of the mailbox in
/// view, those of every folder of its account; for a search of every mailbox, every message. A
/// search of the mailbox or of every mailbox leaves out Deleted Items, Junk E-mail and their
/// subfolders (#493).
pub fn in_view(s: &Session) -> impl Fn(&Message) -> bool + '_ {
    let (everywhere, folders) = view_folders(s);
    move |m: &Message| folders.contains(&m.folder) != everywhere
}

/// The messages the list looks at ([`in_view`]), in order of id as a walk over every message
/// meets them, from the folders' own lists when the session has them counted ([`looked_at`]).
/// A search of every mailbox looks at nearly every message: that is the walk itself, which
/// meets them in order of id already, with no list of them built and sorted at each letter
/// typed.
pub(crate) fn messages_in_view(s: &Session) -> Box<dyn Iterator<Item = &Message> + '_> {
    let (everywhere, folders) = view_folders(s);
    if everywhere {
        return Box::new(s.mailbox.messages.values().map(|m| m.as_ref()).filter(move |m| !folders.contains(&m.folder)));
    }
    let mut out = looked_at(s, everywhere, &folders);
    out.sort_unstable_by_key(|m| m.id);
    Box::new(out.into_iter())
}

/// The folders the list looks in ([`in_view`]), or, for a search of every mailbox (`true`),
/// the folders it leaves out.
fn view_folders(s: &Session) -> (bool, HashSet<Id>) {
    let scope = if Query::parse(&s.view.search).is_empty() { Scope::Folder } else { s.view.scope };
    // The folder in view, or while the list shows every account's of a kind, theirs (#625).
    let here: Vec<Id> = crate::unified::in_view(s).unwrap_or_else(|| vec![s.view.folder]);
    folders_of(s, here, scope)
}

/// The folders a search of `scope` from the folders `here` looks in, or, for a search of every
/// mailbox (`true`), the folders it leaves out ([`view_folders`]).
fn folders_of(s: &Session, here: Vec<Id>, scope: Scope) -> (bool, HashSet<Id>) {
    let mb = &s.mailbox;
    // Deleted and junk mail stays out of a search of a whole mailbox (`account`) or of all.
    let hidden = |account: Option<Id>| -> HashSet<Id> {
        mb.folders
            .iter()
            .filter(|f| account.is_none_or(|a| f.account == a) && matches!(f.kind, FolderKind::Deleted | FolderKind::Junk))
            .flat_map(|f| mb.subtree(f.id))
            .collect()
    };
    // The folders looked in, or (for every mailbox) the folders left out.
    let (everywhere, folders): (bool, HashSet<Id>) = match scope {
        Scope::Folder => (false, here.into_iter().collect()),
        Scope::Subfolders => (false, here.into_iter().flat_map(|f| mb.subtree(f)).collect()),
        Scope::Mailbox => {
            // The mailbox in view: the folder's account's, or with every account's folder of a
            // kind in view (#625), each of theirs.
            let accounts: HashSet<Id> = here.iter().filter_map(|f| mb.folder(*f)).map(|f| f.account).collect();
            let hidden: HashSet<Id> = accounts.iter().flat_map(|a| hidden(Some(*a))).collect();
            let of_accounts = mb.folders.iter().filter(|f| accounts.contains(&f.account) && !hidden.contains(&f.id));
            (false, of_accounts.map(|f| f.id).collect())
        }
        Scope::Everywhere => (true, hidden(None)),
    };
    (everywhere, folders)
}

/// The unread mail a search saved in Favorites finds ([`saved_search_unread`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedSearchUnread {
    /// Every unread message it looked at was decided: this many match, as a click on the search
    /// lists them.
    Found(usize),
    /// An unread message it couldn't say of: whether it matches turns on a body it would have had
    /// to bring in from disk, or one the session's search budget ran out on. The count stops there,
    /// as any number would be one the list may show more than.
    Undecided,
}

impl SavedSearchUnread {
    /// The unread messages it found, when every one it looked at was decided.
    pub fn found(self) -> Option<usize> {
        match self {
            SavedSearchUnread::Found(n) => Some(n),
            SavedSearchUnread::Undecided => None,
        }
    }
}

/// How many unread messages a search saved in Favorites finds (#2626): its query searched with its
/// scope from its folder, as a click on its row lists it, but for the filter in view, which a
/// saved search doesn't keep. A message whose body it would have to bring in from disk to tell,
/// or that the session's search budget runs out on, ends the count as undecided
/// ([`SavedSearchUnread::Undecided`]), so a partial count is never taken for the whole one and no
/// more bodies are searched for a number the row won't show.
/// `None` for a search that needs a folder and has none (its folder was removed: a click searches
/// the folder in view then), or that is empty.
pub fn saved_search_unread(s: &Session, fav: &SearchFavorite) -> Option<SavedSearchUnread> {
    let scope = crate::session::parse_enum::<Scope>(&fav.scope).unwrap_or(Scope::Folder);
    let folder = fav.folder;
    let query = Query::parse(&fav.query).on(s.today(), s.prefs.week_start);
    if query.is_empty() || (folder == 0 && scope != Scope::Everywhere) {
        return None;
    }
    let (everywhere, folders) = folders_of(s, vec![folder], scope);
    let out_of_time = s.search_clock();
    let _pass = mailcraft_model::shown::remembered::pass();
    let mut budget = ShownBudget { work: s.search_work, out_of_time: &out_of_time };
    let offset = |at| s.offset_at(at);
    let unread = looked_at(s, everywhere, &folders).into_iter().filter(|m| !m.read);
    let mut found = 0;
    for m in unread {
        let read = |need| if m.body_is_kept() { Read::default() } else { Read::within(m, need, &mut budget) };
        match query.matches_within(m, offset, |_| None, read) {
            Some(true) => found += 1,
            Some(false) => {}
            None => return Some(SavedSearchUnread::Undecided),
        }
    }
    Some(SavedSearchUnread::Found(found))
}

/// The messages the list looks at ([`in_view`]): those of the folders looked in, from the
/// folders' own lists when the session has them counted ([`Session::fresh_counts`]: a few
/// hundred thousand messages in other folders are then not walked for a list of one), else
/// every message that is in view.
fn looked_at<'a>(s: &'a Session, everywhere: bool, folders: &HashSet<Id>) -> Vec<&'a Message> {
    let mb = &s.mailbox;
    match s.fresh_counts() {
        Some(counts) if !everywhere => {
            folders.iter().flat_map(|f| mb.messages.get_sorted(counts.ids(*f))).map(|m| m.as_ref()).filter(|m| folders.contains(&m.folder)).collect()
        }
        _ => mb.messages.values().map(|m| m.as_ref()).filter(|m| folders.contains(&m.folder) != everywhere).collect(),
    }
}

/// The rows of the list in view, its search working out what bodies show within the session's
/// [`Session::search_work`] and [`Session::search_time`], newest first, as the window's list does
/// ([`Session::rows`]); and how many messages it couldn't say of, which aren't listed: to be told
/// to the owner, never taken for no match. Nothing is brought into memory for it: a body kept on
/// disk is one it can't say of, unless the window's search found it so already. Every list of a search is built within such a budget; there is
/// no way to build one without.
pub fn rows_within(s: &Session) -> (Vec<Row>, usize) {
    let out_of_time = s.search_clock();
    let _pass = mailcraft_model::shown::remembered::pass();
    let mut budget = ShownBudget { work: s.search_work, out_of_time: &out_of_time };
    let (rows, _, _, unsearched) = listing(s, &HashMap::new(), &s.search_hits(), &mut budget);
    (rows, unsearched)
}

/// [`rows`] reading no body: for a list built only to find a row in (the one after a Delete or a
/// Move took messages out of `before`, the rows as they were), which the window builds again,
/// within its budget, after. A message `before` listed matches still (the same search of the
/// same message); of the others, what the window's search read is remembered.
pub(crate) fn rows_read_before(s: &Session, before: &[Row]) -> Vec<Row> {
    let listed: HashMap<Id, bool> = before.iter().flat_map(|r| r.members.iter().chain(std::iter::once(&r.id))).map(|id| (*id, true)).collect();
    listing(s, &listed, &s.search_hits(), &mut ShownBudget::none()).0
}

/// The addresses of the owner's accounts, for To Me.
fn me(s: &Session) -> Vec<&str> {
    s.mailbox.accounts.iter().map(|a| a.email.as_str()).filter(|e| !e.is_empty()).collect()
}

/// Whether `m` matches the filter in view (All, Unread, Flagged…); `me` as from [`me`].
fn filtered(s: &Session, m: &Message, me: &[&str]) -> bool {
    match s.view.filter {
        Filter::All => true,
        Filter::Unread => !m.read,
        Filter::Flagged => m.flag == FlagStatus::Flagged,
        Filter::Attachments => m.has_attachments(),
        Filter::ToMe => m.to.iter().any(|a| me.iter().any(|e| a.email.eq_ignore_ascii_case(e))),
    }
}

/// Of `ids`, those the list in view lists now, without building it (#428): in the folder in view,
/// and matching the filter or kept. For a list with no search: what a search finds, only the
/// list can say.
pub(crate) fn lists(s: &Session, ids: &[Id]) -> std::collections::HashSet<Id> {
    let in_view = in_view(s);
    let me = me(s);
    let kept = s.kept();
    // (The folder's messages are looked through only for conversations of a Gmail category.)
    let gmail = crate::gmail::Shown::of(s, s.mailbox.messages.values().map(|m| m.as_ref()));
    let shows = |m: &Message| {
        in_view(m) && ((gmail.as_ref().is_none_or(|g| g.keeps(m)) && filtered(s, m, &me)) || kept.as_ref().is_some_and(|kept| kept.contains(&m.id)))
    };
    ids.iter().copied().filter(|id| s.mailbox.message(*id).is_some_and(shows)).collect()
}

/// The rows, for a search answered in part already: `decided` says whether each message the word
/// index answered for matches (`Session::search_words`), and `searched` whether each whose body
/// was brought in and let go of again while the search ran did (`Session::load_bodies_for_search`),
/// which a body named only can no longer say. With them, the messages the rows list only because they are selected (#428: they were
/// in this list when they were selected and no longer match the filter or the search), how
/// many messages the list looks at are not fetched whole (a search of them reads their headers
/// and preview alone, R3.2; counted here, in the one pass over the mail, not at every frame), and
/// how many a search couldn't say of: the words of their bodies decide it, and working out what
/// the reading pane shows of them (`Message::shown_within`) didn't fit in `budget`. Those are
/// worked out newest first; one left out is not listed, and is counted, never taken as no match
/// without saying so.
pub(crate) fn listing(
    s: &Session,
    decided: &HashMap<Id, bool>,
    searched: &HashMap<Id, bool>,
    budget: &mut ShownBudget<'_>,
) -> (Vec<Row>, Vec<Id>, usize, usize) {
    let mb = &s.mailbox;
    let query = s.search_query();
    let (everywhere, folders) = view_folders(s);
    let me = me(s);
    let kept = s.kept();
    let mut kept_only = Vec::new();
    let mut unfetched = 0usize;
    let looked = looked_at(s, everywhere, &folders);
    // A Gmail category of the Inbox shows the Inbox's mail Gmail put in it (#911).
    let gmail = crate::gmail::Shown::of(s, looked.iter().copied());
    let offsets = s.offsets();
    let offset = |at| offsets(at);
    // Whether each matches, as far as can be said without reading a body's HTML (`None`: that is
    // still to do).
    let mut judged: Vec<(&Message, Option<bool>)> = looked
        .into_iter()
        .map(|m| {
            unfetched = unfetched.saturating_add(usize::from(m.unfetched));
            let hit = if !(gmail.as_ref().is_none_or(|g| g.keeps(m)) && filtered(s, m, &me)) {
                Some(false)
            } else if query.is_empty() {
                Some(true)
            } else {
                match decided.get(&m.id).or_else(|| searched.get(&m.id).filter(|_| m.body_is_kept())) {
                    Some(hit) => Some(*hit),
                    // (A body with HTML is looked up, or worked out, below.)
                    None => query.matches_within(
                        m,
                        offset,
                        |_| None,
                        |need| {
                            if m.body.html.is_none() && !m.body_is_kept() { Read::within(m, need, &mut ShownBudget::none()) } else { Read::default() }
                        },
                    ),
                }
            };
            (m, hit)
        })
        .collect();
    // The rest, newest first: what is remembered of each, else worked out as far as the budget goes.
    let mut costly: Vec<usize> = judged.iter().enumerate().filter(|(_, (_, hit))| hit.is_none()).map(|(i, _)| i).collect();
    costly.sort_by_cached_key(|i| judged.get(*i).map(|(m, _)| std::cmp::Reverse((when(m), m.id))));
    // (A body kept on disk, not brought in for the search, is one it can't say of: its text isn't
    // here, and is no match only once it has been read.)
    for i in costly {
        let Some((m, hit)) = judged.get_mut(i) else { continue };
        let m: &Message = m;
        *hit = query.matches_within(m, offset, |_| None, |need| if m.body_is_kept() { Read::default() } else { Read::within(m, need, budget) });
    }
    let mut unsearched = 0usize;
    let mut shown: Vec<&Message> = judged
        .into_iter()
        .filter(|(m, hit)| {
            let told = hit.is_some();
            let hit = hit.unwrap_or(false);
            // A selected message stays while it is selected, though it was read or its flag was
            // cleared; `in_view` above still applies, so one deleted, or moved out of the folder in
            // view, is gone. (Listed so, it isn't counted as left out of the search too.)
            if !hit && kept.as_ref().is_some_and(|kept| kept.contains(&m.id)) {
                kept_only.push(m.id);
                return true;
            }
            unsearched = unsearched.saturating_add(usize::from(!told));
            hit
        })
        .map(|(m, _)| m)
        .collect();

    let desc = s.view.sort_descending;
    if !s.view.then_by.is_empty() {
        sort_by_keys(mb, &mut shown, s.view.sort, desc, &s.view.then_by);
    } else if matches!(s.view.sort, SortBy::Date | SortBy::Importance | SortBy::Categories) {
        sort_by_dates(&mut shown, s.view.sort, desc);
    } else {
        sort_by_words(mb, &mut shown, s.view.sort, desc);
    }

    if s.view.sort == SortBy::Categories {
        return (by_category(s, &shown, desc), kept_only, unfetched, unsearched);
    }

    let mut out: Vec<Row> = Vec::new();
    if s.view.conversations && s.view.sort == SortBy::Date {
        // One row per conversation, where its newest (or, ascending, oldest) message sorts: the
        // messages of one thread with one topic (#795).
        let threads = s.threads();
        let mut index: HashMap<(Id, ThreadKey), usize> = HashMap::new();
        for m in &shown {
            match index.entry((m.account, threads.key(m.id))) {
                std::collections::hash_map::Entry::Occupied(at) => {
                    if let Some(row) = out.get_mut(*at.get()) {
                        row.members.push(m.id);
                        row.unread += usize::from(!m.read);
                    }
                }
                std::collections::hash_map::Entry::Vacant(at) => {
                    at.insert(out.len());
                    out.push(Row::of(m, 0));
                }
            }
        }
        // Without a search, the rest of each conversation, in the account's other folders: a
        // reply in Sent Items is part of it (#503). (A search lists what it finds where it
        // looks, both copies of one sent to oneself too: deleting the row deletes each.)
        if query.is_empty() {
            elsewhere(s, &me, kept.as_deref(), (&threads, &index), &mut out, &mut kept_only);
            // One the owner sent to themselves counts once, as in the reading pane: the copy listed
            // here, else the one that arrived.
            let sent = mb.sent_folders();
            let digest = s.words_digest();
            for row in out.iter_mut().filter(|r| !r.others.is_empty()) {
                let all: Vec<&Message> = row.members.iter().chain(&row.others).filter_map(|id| mb.message(*id)).collect();
                let members: HashSet<Id> = row.members.iter().copied().collect();
                let twice = mailcraft_model::second_copies(&sent, &all, |m| members.contains(&m.id), &digest);
                row.others.retain(|id| !twice.contains(id));
            }
        }
        let newest = |id: &Id| std::cmp::Reverse(mb.message(*id).map(|m| (when(m), m.id)));
        for row in &mut out {
            // Newest first inside a conversation, and the row shows the newest.
            // (Each one's key worked out once: a lookup at every comparison took a third of the
            // time a list of 100,000 messages took to build.)
            if row.members.len() > 1 {
                row.members.sort_by_cached_key(newest);
            }
            if row.others.len() > 1 {
                row.others.sort_by_cached_key(newest);
            }
            if let Some(first) = row.members.first() {
                row.id = *first;
            }
        }
        if !s.view.open.is_empty() {
            out = opened(s, &threads, out);
        }
    } else {
        out.extend(shown.iter().map(|m| Row::of(m, 0)));
    }

    // Show in Groups off: the sorted rows, no headings. (A message under its open conversation is
    // under its conversation's heading.) A row of each message `shown` has, in its order, is
    // that message's, without looking it up.
    if s.prefs.show_groups {
        let direct = out.len() == shown.len() && out.iter().zip(&shown).all(|(r, m)| r.id == m.id);
        let mut last: Option<Heading> = None;
        let mut headings = Headings { s, today: s.today(), offsets: s.offsets(), last: None };
        // Where the rows go on without a heading after a group (arranged by subject or size, the
        // rows after Pinned): no group goes on there (#929).
        let mut no_heading = HashSet::new();
        // (Looked through once: most lists have no snoozed mail that came back.)
        let back = s.view.sort == SortBy::Date && shown.iter().any(|m| m.came_back());
        for (i, row) in out.iter_mut().enumerate().filter(|(_, r)| r.under.is_none()) {
            let m = if direct { shown.get(i).copied() } else { mb.message(row.id) };
            // (A conversation's row is on top for any of its messages, not only its newest.)
            let top = back && came_back(s, row);
            let heading = if top { Some(Heading::Pinned) } else { m.and_then(|m| headings.of(m)) };
            if heading != last {
                row.group = heading.as_ref().map(Heading::label);
                row.group_key = heading.as_ref().map(|h| h.key(s.view.sort));
                if heading.is_none() {
                    no_heading.insert(i);
                }
                last = heading;
            }
        }
        // The groups the owner collapsed in this folder, while nothing is searched for (#929).
        // Arranged by categories nothing folds today either way, because those headings come from
        // `by_category` and not from `heading`, so `folded` finds none to fold; the arrangement is
        // named here all the same, where `collapse` and `can_collapse_all` name it, so that a
        // change to how those rows are built can't quietly start folding a list in which a message
        // is listed under each of its categories.
        if Query::parse(&s.view.search).is_empty() && s.view.sort != SortBy::Categories && s.prefs.collapsed_in(s.view.folder).next().is_some() {
            out = folded(s, out, &no_heading);
        }
    }
    (out, kept_only, unfetched, unsearched)
}

/// `rows` with each group the owner collapsed in the folder in view as one row (#929): its first
/// row, standing for every message of the group ([`Row::folded`]). Pinned stays open while it holds
/// snoozed mail that came back (#949): that is there to be seen.
/// `no_heading` are the rows (by their place in `rows`) where the list goes on without a heading.
fn folded(s: &Session, rows: Vec<Row>, no_heading: &HashSet<usize>) -> Vec<Row> {
    let pinned = Heading::Pinned.key(SortBy::Date);
    // (Wherever in the list: Pinned may be there twice, with a conversation of another heading between.)
    let shown = s.view.sort == SortBy::Date && rows.iter().any(|r| came_back(s, r));
    let mut out: Vec<Row> = Vec::with_capacity(rows.len());
    // Whether the rows now are of a collapsed group, whose first row is the last of `out`.
    let mut folding = false;
    for (i, row) in rows.into_iter().enumerate() {
        if no_heading.contains(&i) {
            folding = false;
        }
        if let Some(group) = &row.group_key {
            folding = s.prefs.is_collapsed(s.view.folder, group) && !(shown && *group == pinned);
            if folding {
                // A conversation's messages under it come with it (they are its members). The
                // rows it stands for are counted as `listed` counts them: a message's second row
                // (under a second category) not again.
                let listed = usize::from(row.copy == 0);
                out.push(Row { folded: Some(listed), open: false, under: None, copy: 0, ..row });
                continue;
            }
        }
        match out.last_mut() {
            Some(head) if folding => {
                // (A message listed under its open conversation is one of that row's members.)
                if row.under.is_none() {
                    head.members.extend(row.members);
                    head.others.extend(row.others);
                    head.unread = head.unread.saturating_add(row.unread);
                    if row.copy == 0 {
                        head.folded = head.folded.map(|n| n + 1);
                    }
                }
            }
            _ => out.push(row),
        }
    }
    out
}

/// `shown` in the order of a sort by name, size, files or flag (From, Subject, Size,
/// Attachments, Flag): pinned first, ids breaking ties. What a comparison needs that costs more
/// than reading a field (a sender's or a subject's name folded, who a sent message is to, whether
/// a message has files) is worked out once for each message, not at each comparison.
fn sort_by_words(mb: &mailcraft_model::Mailbox, shown: &mut Vec<&Message>, sort: SortBy, desc: bool) {
    let name = |m: &Message| match sort {
        // In Sent Items, Drafts and the Outbox, by who the mail is to, as the rows name them.
        SortBy::From => crate::columns::person_key(mb, m),
        SortBy::Subject => m.topic().to_lowercase(),
        _ => String::new(),
    };
    let rank = |m: &Message| match sort {
        SortBy::Attachments => u8::from(crate::columns::sorts_with_files(m)),
        SortBy::Flag => flag_order(m.flag),
        _ => 0,
    };
    let mut keyed: Vec<(String, u8, &Message)> = shown.iter().map(|m| (name(m), rank(m), *m)).collect();
    keyed.sort_by(|(an, ar, a), (bn, br, b)| {
        let key = match sort {
            // Within one sender or subject, newest first when the names run A to Z.
            SortBy::From | SortBy::Subject => an.cmp(bn).then(when(b).cmp(&when(a))),
            // As the row says it (#273): the server's size for what isn't here; one not known
            // counts as the smallest.
            // Within one size, newest first as within one sender (#1511).
            SortBy::Size => a.list_size().cmp(&b.list_size()).then(when(b).cmp(&when(a))),
            SortBy::Attachments | SortBy::Flag => ar.cmp(br).then(when(a).cmp(&when(b))),
            SortBy::Importance => a.importance.cmp(&b.importance).then(when(a).cmp(&when(b))),
            // Newest first; `by_category` then lists each under its categories.
            SortBy::Categories => when(b).cmp(&when(a)),
            SortBy::Date => when(a).cmp(&when(b)),
            SortBy::Read => (!a.read).cmp(&!b.read).then(when(a).cmp(&when(b))),
        };
        // Pinned messages stay on top whichever way the list is sorted; ids break ties so the
        // order never depends on the map's iteration.
        // The categories, not the dates, are what turning the list over turns over.
        let key = if desc && sort != SortBy::Categories { key.reverse() } else { key };
        b.pinned.cmp(&a.pinned).then(key).then(b.id.cmp(&a.id))
    });
    shown.clear();
    shown.extend(keyed.into_iter().map(|k| k.2));
}

/// What one key of a sort by several keys compares, taken once from each message.
#[derive(Default)]
struct Keyed {
    when: Option<Timestamp>,
    name: String,
    size: Option<u64>,
    rank: u8,
}

/// `shown` arranged by `primary` and then by each of `then` (#2828), pinned mail on top, what
/// every key ranks alike newest first and then by id. Each key compares its own value alone;
/// the keys are worked out once for each message, as in [`sort_by_words`]. Categories, which
/// groups the rows, only ever leads: its own order is then left to the keys after it.
fn sort_by_keys(mb: &mailcraft_model::Mailbox, shown: &mut Vec<&Message>, primary: SortBy, desc: bool, then: &[SortKey]) {
    let keys: Vec<SortKey> = std::iter::once(SortKey { by: primary, descending: desc }).chain(then.iter().copied()).collect();
    let take = |m: &Message, by: SortBy| -> Keyed {
        match by {
            SortBy::Date => Keyed { when: Some(when(m)), ..Keyed::default() },
            SortBy::From => Keyed { name: crate::columns::person_key(mb, m), ..Keyed::default() },
            SortBy::Subject => Keyed { name: m.topic().to_lowercase(), ..Keyed::default() },
            SortBy::Size => Keyed { size: m.list_size(), ..Keyed::default() },
            SortBy::Importance => Keyed { rank: m.importance as u8, ..Keyed::default() },
            SortBy::Attachments => Keyed { rank: u8::from(crate::columns::sorts_with_files(m)), ..Keyed::default() },
            SortBy::Flag => Keyed { rank: flag_order(m.flag), ..Keyed::default() },
            SortBy::Read => Keyed { rank: u8::from(!m.read), ..Keyed::default() },
            SortBy::Categories => Keyed::default(),
        }
    };
    let mut rows: Vec<(Vec<Keyed>, Timestamp, &Message)> =
        shown.iter().map(|m| (keys.iter().map(|k| take(m, k.by)).collect(), when(m), *m)).collect();
    rows.sort_by(|(ak, aw, a), (bk, bw, b)| {
        let mut order = on_top(b, primary).cmp(&on_top(a, primary));
        for (i, k) in keys.iter().enumerate() {
            if order.is_ne() {
                break;
            }
            let (x, y) = match (ak.get(i), bk.get(i)) {
                (Some(x), Some(y)) => (x, y),
                _ => continue,
            };
            let o = x.when.cmp(&y.when).then_with(|| x.name.cmp(&y.name)).then_with(|| x.size.cmp(&y.size)).then_with(|| x.rank.cmp(&y.rank));
            // The categories, not the dates, are what turning the list over turns over.
            order = if k.descending && k.by != SortBy::Categories { o.reverse() } else { o };
        }
        order.then_with(|| bw.cmp(aw)).then_with(|| b.id.cmp(&a.id))
    });
    shown.clear();
    shown.extend(rows.into_iter().map(|r| r.2));
}

/// `shown` in the order of a sort by date, importance or categories, as [`sort_by_words`]
/// would put it: from what the order needs of each message, taken once and side by side,
/// rather than read from both messages at each of the two million comparisons a list of
/// 100,000 makes.
fn sort_by_dates(shown: &mut Vec<&Message>, sort: SortBy, desc: bool) {
    let mut keyed: Vec<(bool, Timestamp, Importance, Id, &Message)> =
        shown.iter().map(|m| (on_top(m, sort), when(m), m.importance, m.id, *m)).collect();
    keyed.sort_unstable_by(|a, b| {
        let key = match sort {
            SortBy::Importance => a.2.cmp(&b.2).then(a.1.cmp(&b.1)),
            SortBy::Categories => b.1.cmp(&a.1),
            _ => a.1.cmp(&b.1),
        };
        let key = if desc && sort != SortBy::Categories { key.reverse() } else { key };
        b.0.cmp(&a.0).then(key).then(b.3.cmp(&a.3))
    });
    shown.clear();
    shown.extend(keyed.into_iter().map(|k| k.4));
}

/// The messages of the conversations of `rows` in the account's other folders (#503), as the
/// reading pane's conversation takes them ([`Mailbox::conversation_skips`]: none in Deleted Items
/// or Junk E-mail or under them, unless the list is of that folder), that the filter in view lists or that stay
/// in it while selected (`kept`, #428, and then in `kept_only` too): each in its row's `others`.
/// For a list without a search, all of whose rows are of the folder in view; `index` is where
/// each conversation's row is, by its account and its key.
///
/// [`Mailbox::conversation_skips`]: mailcraft_model::Mailbox::conversation_skips
fn elsewhere(
    s: &Session,
    me: &[&str],
    kept: Option<&HashSet<Id>>,
    (threads, index): (&ThreadIndex, &HashMap<(Id, ThreadKey), usize>),
    rows: &mut [Row],
    kept_only: &mut Vec<Id>,
) {
    let mb = &s.mailbox;
    // Each account's folder in view: one, or every account's of a kind (#625).
    let here: Vec<Id> = crate::unified::in_view(s).unwrap_or_else(|| vec![s.view.folder]);
    for folder in here {
        let Some(account) = mb.folder(folder).map(|f| f.account) else { continue };
        let skips = mb.conversation_skips(account, folder);
        // The account's other folders, from their own lists when the session has them counted
        // ([`Session::fresh_counts`]), else from a walk over every message.
        let others: Vec<&Message> = match s.fresh_counts() {
            Some(counts) => mb
                .folders
                .iter()
                .filter(|f| f.account == account && f.id != folder && !skips.contains(&f.id))
                .flat_map(|f| counts.ids(f.id))
                .filter_map(|id| mb.message(*id))
                .collect(),
            None => mb.messages.values().map(|m| m.as_ref()).collect(),
        };
        for m in others {
            if m.account != account || m.folder == folder || skips.contains(&m.folder) {
                continue;
            }
            let hit = filtered(s, m, me);
            if !hit && !kept.is_some_and(|kept| kept.contains(&m.id)) {
                continue;
            }
            if let Some(row) = index.get(&(m.account, threads.key(m.id))).and_then(|i| rows.get_mut(*i)) {
                row.others.push(m.id);
                if !hit {
                    kept_only.push(m.id);
                }
            }
        }
    }
}

/// `rows`, with the messages of each open conversation (#503) listed under its row, newest first,
/// whichever folder each is in. The newest one's own row there is its copy 1: copy 0 is the
/// conversation's row.
fn opened(s: &Session, threads: &ThreadIndex, rows: Vec<Row>) -> Vec<Row> {
    let mb = &s.mailbox;
    let open: HashSet<&(Id, ThreadKey)> = s.view.open.iter().collect();
    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows {
        row.open = row.conversation() && mb.message(row.id).is_some_and(|m| open.contains(&(m.account, threads.key(m.id))));
        if !row.open {
            out.push(row);
            continue;
        }
        let mut under: Vec<&Message> = row.members.iter().chain(&row.others).filter_map(|id| mb.message(*id)).collect();
        under.sort_by_key(|m| std::cmp::Reverse((when(m), m.id)));
        let head = row.id;
        let listed: Vec<Row> = under.into_iter().map(|m| Row { under: Some(head), ..Row::of(m, u16::from(m.id == head)) }).collect();
        out.push(row);
        out.extend(listed);
    }
    out
}

/// The list arranged by categories, as Outlook arranges it: a message is listed under each of its
/// categories, those with none under "No category" first, then the categories A to Z (Z to A
/// turned over), newest first under each. A pinned message is listed once, on top. `shown` is
/// sorted already: pinned first, then newest first.
///
/// Show in Groups off doesn't apply: a message is listed under each of its categories, which takes
/// the headings, so they stay. Outlook does the same: unticking it there leaves a list arranged by
/// categories grouped as it was (observed 2026-10-22).
fn by_category(s: &Session, shown: &[&Message], desc: bool) -> Vec<Row> {
    let spelling = category_spellings(s, shown.iter().map(|m| (m.account, m.categories.as_slice())));
    // (heading's folded name, message); the sort is stable, so under each heading `shown`'s order stays.
    let mut placed: Vec<(Option<String>, &Message)> = Vec::new();
    for m in shown {
        let names = if m.pinned { Vec::new() } else { category_names(&m.categories) };
        if names.is_empty() {
            placed.push((None, m));
        }
        placed.extend(names.into_iter().map(|name| (Some(name), *m)));
    }
    placed.sort_by_cached_key(|(name, m)| (std::cmp::Reverse(m.pinned), if desc { Err(std::cmp::Reverse(name.clone())) } else { Ok(name.clone()) }));
    let mut copies: HashMap<Id, u16> = HashMap::new();
    let mut last: Option<(String, bool)> = None;
    let mut out = Vec::with_capacity(placed.len());
    for (name, m) in placed {
        let copy = copies.entry(m.id).or_default();
        let mut row = Row::of(m, *copy);
        *copy = copy.saturating_add(1);
        let (label, category) = if m.pinned {
            ("Pinned".to_string(), false)
        } else {
            match name {
                Some(n) => (spelling.get(&n).map_or(n.clone(), |k| k.to_string()), true),
                None => (NO_CATEGORY.to_string(), false),
            }
        };
        let key = (fold(&label), category);
        if last.as_ref() != Some(&key) {
            let kind = if m.pinned { "pinned" } else { SortBy::Categories.group_kind() };
            row.group_key = Some(crate::Prefs::group_key(kind, &label));
            row.group = Some(label);
            row.category = category;
            last = Some(key);
        }
        out.push(row);
    }
    out
}

/// The row a message is in (its first, when it is listed more than once): its own before a
/// conversation's that has it (#503: under its open conversation).
pub fn position(rows: &[Row], id: Id) -> Option<usize> {
    rows.iter().position(|r| r.id == id).or_else(|| rows.iter().position(|r| r.members.contains(&id)))
}

/// The row numbered `copy` of a message's rows, or its first when it has fewer.
pub fn position_of(rows: &[Row], id: Id, copy: u16) -> Option<usize> {
    rows.iter().position(|r| r.id == id && r.copy == copy).or_else(|| position(rows, id))
}

/// How many messages (or conversations) the list shows: one listed under several categories
/// counts once, and the messages listed under an open conversation are its row's. A collapsed
/// group (#929) counts what it stands for, as it did open.
pub fn listed(rows: &[Row]) -> usize {
    rows.iter().filter(|r| r.copy == 0 && r.under.is_none()).map(|r| r.folded.unwrap_or(1)).sum()
}

/// Items arranged by categories, as Outlook lists them: each under each of its categories, those
/// with none first, then the categories A to Z, in the order the items come in under each. Takes
/// each item's id, its account and its categories; gives each row's heading (an index into the
/// names given back, `None` for no category) and the names.
pub fn items_by_category<'a>(s: &crate::Session, items: impl IntoIterator<Item = (Id, Id, &'a [String])>) -> (Vec<(Id, Option<u32>)>, Vec<String>) {
    let items: Vec<(Id, Id, &[String])> = items.into_iter().collect();
    let spelling = category_spellings(s, items.iter().map(|(_, account, categories)| (*account, *categories)));
    // (the heading's folded name, the item)
    let mut placed: Vec<(Option<String>, Id)> = Vec::new();
    for (id, _, categories) in items {
        let filed = category_names(categories);
        if filed.is_empty() {
            placed.push((None, id));
        }
        placed.extend(filed.into_iter().map(|name| (Some(name), id)));
    }
    // Stable, so under each heading the items keep the order they came in.
    placed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut names: Vec<String> = Vec::new();
    let mut last: Option<String> = None;
    let rows = placed
        .into_iter()
        .map(|(name, id)| match name {
            None => (id, None),
            Some(name) => {
                // Sorted by name, so a name not last seen is a new one, spelt as the mailbox spells it.
                if last.as_ref() != Some(&name) {
                    names.push(spelling.get(&name).map_or_else(|| name.clone(), |k| (*k).to_string()));
                    last = Some(name);
                }
                (id, Some(u32::try_from(names.len().saturating_sub(1)).unwrap_or(u32::MAX)))
            }
        })
        .collect();
    (rows, names)
}

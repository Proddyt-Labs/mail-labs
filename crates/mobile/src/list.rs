// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The message list the phone shows: the windowed query with everything the list's bar offers
//! (filter, Inbox split tab, conversations, search), and the row of tabs of an Inbox split.
//! Read-only: the session's own view (the folder in view, its filter, search and selection) is
//! as it was when the query is answered, so a list drawn here never moves the desktop's state.

use mailcraft_engine::{Filter, Scope, Session, unified};
use mailcraft_model::{FolderKind, GmailCategory};
use serde_json::Value;

use crate::queries::row;
use crate::records::{CategoryList, CategoryRecord, InboxSplit, ListQuery, MessageWindow, SplitTab};
use crate::text;
use crate::{Core, CoreError};

/// The commands a new-mail notification's button may run ([`Core::notice_command`]).
pub const NOTICE_COMMANDS: [&str; 5] = ["mail.delete", "mail.archive", "mail.junk", "mail.markRead", "mail.flag"];

/// The longest search text read; more is cut.
const MAX_SEARCH: usize = 256;
/// The longest filter or Inbox split code kept while a query waits: every known one is shorter, so
/// a longer one stays unknown when cut.
const MAX_CODE: usize = 32;

/// `q` cut to what is read of it, before it waits for the session thread (the caller's own strings
/// would otherwise live as long as the call waits), and the bytes it holds meanwhile.
pub(crate) fn held(q: ListQuery) -> (ListQuery, usize) {
    let q = ListQuery {
        filter: text::clip(&q.filter, MAX_CODE),
        split: text::clip(&q.split, MAX_CODE),
        search: text::clip(q.search.trim(), MAX_SEARCH),
        ..q
    };
    let bytes = q.filter.len().saturating_add(q.split.len()).saturating_add(q.search.len());
    (q, bytes)
}

fn bad(message: &str) -> CoreError {
    CoreError::BadRequest { reason: message.to_string() }
}

/// Resolve the desktop's five All Accounts codes before queueing the request. A unified
/// list has neither a caller-selected anchor nor an account-specific Inbox tab.
fn unified_kind(code: &str, q: &ListQuery) -> Result<FolderKind, CoreError> {
    if q.folder != 0 || !q.split.is_empty() {
        return Err(bad("All Accounts takes no folder or Inbox tab"));
    }
    unified::KINDS.into_iter().find(|kind| kind.code() == code).ok_or_else(|| bad("unknown All Accounts folder"))
}

/// The rows of the list `q` asks for; `conversations` is whether it folds conversations (`None`:
/// as the session's own view does). The session's view and selection are as they were after. A
/// search brings in the bodies kept on this phone and works out what they show within the
/// session's time and work for it, newest first, as the desktop's list does (`Session::rows`):
/// the second number is how many messages it couldn't say of, which aren't among the rows. The
/// rows are kept while nothing changes, so the same call pages through the same list.
fn rows_of(
    s: &mut Session,
    q: &ListQuery,
    kind: Option<FolderKind>,
    conversations: Option<bool>,
) -> Result<(std::sync::Arc<Vec<mailcraft_engine::list::Row>>, usize), CoreError> {
    let filter: Filter = serde_json::from_value(Value::String(q.filter.clone())).map_err(|_| bad("that filter is not known"))?;
    let folder = match kind {
        Some(_) if !unified::offered(&s.mailbox) => return Err(bad("All Accounts needs at least two mailboxes")),
        Some(k) => unified::anchor(&s.mailbox, k).ok_or_else(|| bad("no account has that folder"))?,
        None if s.mailbox.folder(q.folder).is_none() => return Err(bad("there is no such folder")),
        None => q.folder,
    };
    let split = if q.split.is_empty() {
        None
    } else {
        let category = GmailCategory::parse(&q.split).ok_or_else(|| bad("that Inbox split tab is not known"))?;
        if !mailcraft_engine::gmail::has_categories(s, q.folder) {
            return Err(bad("that folder has no Inbox split"));
        }
        Some((q.folder, category))
    };
    // The list is built over a view made for this query alone, and the view is put back after.
    // The selection's stays are set aside, and put back, too: a message a selection keeps in the
    // list it was made in would show though it fails the filter.
    let saved = s.view.clone();
    let stays = s.sel.stays.take();
    s.view.folder = folder;
    s.view.unified = kind;
    s.view.filter = filter;
    s.view.search = text::clip(q.search.trim(), MAX_SEARCH);
    s.view.scope = if q.everywhere { Scope::Everywhere } else { Scope::Folder };
    s.view.gmail = split;
    if let Some(on) = conversations {
        s.view.conversations = on;
    }
    s.view.open.clear();
    let rows = s.rows();
    let unsearched = s.unsearched;
    s.view = saved;
    s.sel.stays = stays;
    Ok((rows, unsearched))
}

/// The window of `count` rows from `offset` of the list `q` asks for; `conversations` as for [`rows_of`].
pub(crate) fn window(
    s: &mut Session,
    q: &ListQuery,
    kind: Option<FolderKind>,
    conversations: Option<bool>,
    offset: u32,
    count: usize,
) -> Result<MessageWindow, CoreError> {
    let (rows, unsearched) = rows_of(s, q, kind, conversations)?;
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let window = rows.iter().skip(start).take(count).filter_map(|r| s.mailbox.message(r.id).map(|m| row(s, m, r))).collect();
    Ok(MessageWindow {
        rev: s.rev(),
        folder: q.folder,
        total: text::count_of(rows.len()),
        offset,
        rows: window,
        unsearched: text::count_of(unsearched),
    })
}

impl Core {
    async fn list_window(&self, kind: Option<FolderKind>, query: ListQuery, offset: u32, count: u32) -> Result<MessageWindow, CoreError> {
        let count = text::window(count);
        let (query, bytes) = held(query);
        self.call_holding(bytes, move |s| window(s, &query, kind, Some(query.conversations), offset, count)).await
    }

    async fn list_members(&self, kind: Option<FolderKind>, query: ListQuery, id: u64) -> Result<Vec<u64>, CoreError> {
        let (query, bytes) = held(query);
        self.call_holding(bytes, move |s| {
            let (rows, _) = rows_of(s, &query, kind, Some(query.conversations))?;
            Ok(rows.iter().find(|r| r.id == id).map(|r| r.members.iter().copied().take(mailcraft_engine::p::MAX_IDS).collect()).unwrap_or_default())
        })
        .await
    }
}

#[uniffi::export]
impl Core {
    /// A window of the message list `query` asks for: `count` rows (1 to 200) from row `offset`,
    /// stamped with the revision it was read at. A search reads what is on this phone: the
    /// sender, the subject and the preview of each message (what is not fetched yet has its
    /// headers and preview only), and the text of bodies as far as its time allows, newest first
    /// (`unsearched` says how many it didn't get to).
    pub async fn message_list(&self, query: ListQuery, offset: u32, count: u32) -> Result<MessageWindow, CoreError> {
        self.list_window(None, query, offset, count).await
    }

    /// All Accounts over the engine's inbox, drafts, sent, deleted or archive folders.
    /// Pass folder zero and no split. Each row retains its message's own account and folder.
    pub async fn unified_message_list(&self, kind: String, query: ListQuery, offset: u32, count: u32) -> Result<MessageWindow, CoreError> {
        let folder = unified_kind(&kind, &query)?;
        drop(kind);
        self.list_window(Some(folder), query, offset, count).await
    }

    /// Every message the row of `id` stands for in the list `query` asks for, newest first (a
    /// conversation's row can stand for more than the ids a window's row carries), at most
    /// [`mailcraft_engine::p::MAX_IDS`]: what a command on that row names. Empty when the list has no
    /// row for `id` (it changed since the row was read).
    pub async fn row_members(&self, query: ListQuery, id: u64) -> Result<Vec<u64>, CoreError> {
        self.list_members(None, query, id).await
    }

    /// The messages a row in [`Core::unified_message_list`] stands for, using the same view.
    pub async fn unified_row_members(&self, kind: String, query: ListQuery, id: u64) -> Result<Vec<u64>, CoreError> {
        let folder = unified_kind(&kind, &query)?;
        drop(kind);
        self.list_members(Some(folder), query, id).await
    }

    /// A new-mail notification's button: `command` (one of [`NOTICE_COMMANDS`], the list's own) on
    /// message `id` alone, only while it is still in `folder`, where the notification found it. The
    /// look and the command are one step on the session's thread, so nothing (a list command, a
    /// synchronisation) moves the message in between, and a second Delete never finds it still
    /// there and deletes it for good. `false` when it is gone or elsewhere and nothing was done; an
    /// error when the command failed, the mailbox as it was.
    pub async fn notice_command(&self, id: u64, folder: u64, command: String) -> Result<bool, CoreError> {
        if !NOTICE_COMMANDS.contains(&command.as_str()) {
            return Err(CoreError::BadRequest { reason: "not a command a notification's button runs".to_string() });
        }
        self.call(move |s| {
            if s.mailbox.message(id).map(|m| m.folder) != Some(folder) {
                return Ok(false);
            }
            // (Nobody can be asked from a notification: what a Delete would remove for good stays.)
            if command == "mail.delete" && s.mailbox.deletes_for_good(&[id]) > 0 {
                return Err(CoreError::Failed { reason: "it would be deleted for good, which the owner is asked about in the app".to_string() });
            }
            s.run(&command, &serde_json::json!({ "ids": [id] }))?;
            Ok(true)
        })
        .await
    }

    /// The list's Delete of `ids`. Those in Deleted Items (or whose account has none) go for good,
    /// which the owner is asked about first: when more of them would than the `agreed` number,
    /// nothing is done and that number is the answer. 0: deleted. The count and the command are one
    /// step on the session's thread, so nothing moves a message in between.
    pub async fn delete_mail(&self, ids: Vec<u64>, agreed: u32) -> Result<u32, CoreError> {
        self.call(move |s| {
            let going = u32::try_from(s.mailbox.deletes_for_good(&ids)).unwrap_or(u32::MAX);
            if going > agreed {
                return Ok(going);
            }
            s.run("mail.delete", &serde_json::json!({ "ids": ids }))?;
            Ok(0)
        })
        .await
    }

    /// The categories mail of `account` can be given (0: the list shared by accounts that keep
    /// none of their own), with their colours.
    pub async fn categories(&self, account: u64) -> Result<CategoryList, CoreError> {
        self.call(move |s| {
            let categories = text::first(s.mailbox.categories_of(account), text::MAX_LISTED, |c| CategoryRecord {
                name: text::clip(&c.name, text::MAX_NAME),
                color: (u32::from(c.color.0) << 16) | (u32::from(c.color.1) << 8) | u32::from(c.color.2),
            });
            Ok(CategoryList { rev: s.rev(), categories })
        })
        .await
    }

    /// The tabs over `folder` when it is an Inbox its server divides (Gmail's categories, for an
    /// account that shows them and whose mail Gmail sorted), with their counts; no tabs else.
    pub async fn inbox_split(&self, folder: u64) -> Result<InboxSplit, CoreError> {
        self.call(move |s| {
            if s.mailbox.folder(folder).is_none() {
                return Err(bad("there is no such folder"));
            }
            let rev = s.rev();
            if !mailcraft_engine::gmail::listed_under(s, folder) {
                return Ok(InboxSplit { rev, folder, tabs: Vec::new() });
            }
            let counts = s.folder_counts();
            let tabs = GmailCategory::ALL
                .iter()
                .map(|c| {
                    let held = counts.gmail(folder, *c);
                    SplitTab {
                        code: c.code().to_string(),
                        name: c.name().to_string(),
                        unread: text::count_of(held.unread),
                        total: text::count_of(held.total),
                    }
                })
                .collect();
            Ok(InboxSplit { rev, folder, tabs })
        })
        .await
    }
}

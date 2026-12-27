// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `SyncFolderHierarchy` ([MS-OXWSSYNC]): the folders of the mailbox, and what changed in them
//! since the sync state the server gave last time.
//!
//! The mail folders lie under `msgfolderroot` (in the archive, `archivemsgfolderroot`); that is
//! what is synchronised. The first read
//! (no state) brings every folder as a `Create`; later reads bring the `Create`, `Update` and
//! `Delete` of the folders that changed. A folder that is not a mail folder (a calendar, contacts,
//! tasks, notes: its `FolderClass` is not `IPF.Note`) is skipped and counted: it is not this
//! slice's, and the count is told once per run (E7), never its name.

use mailcraft_model::FolderKind;
use mailcraft_model::listed_folder_name;
use mailcraft_model::sync::GraphFolder;

use crate::error::Error;
use crate::folder::{FolderId, Store, valid_id};
use crate::reply::{Reach, Reply};
use crate::soap::{Element, MESSAGES, TYPES};
use crate::xml::Node;

/// Most folders one answer is read for.
pub const MAX_FOLDERS: usize = 20_000;

/// The request `SyncFolderHierarchy` of the mail folders, from `state` (empty: from the start).
#[derive(Clone, PartialEq, Eq)]
pub struct SyncFolderHierarchy {
    state: String,
    store: Store,
}

impl std::fmt::Debug for SyncFolderHierarchy {
    /// Whether there is a state; the state is the server's.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncFolderHierarchy").field("state", &!self.state.is_empty()).field("store", &self.store).finish()
    }
}

/// What the server said in answer.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct HierarchyPage {
    /// The state to go on from.
    pub state: String,
    /// The answer reaches the last folder (`IncludesLastFolderInRange`).
    pub last: bool,
    /// How far the answer takes the list, for the check before a folder is deleted for good, and for a
    /// run whether the answer is whole. Without the flag `last` is true, but it is no proof that the
    /// list ended: by [MS-OXWSSYNC] the flag, where there is one, is `true`, so an answer without it may
    /// be one that more follow (#3141).
    pub reach: Reach,
    /// Folders created or updated, as the server says them. `kind` is `Custom` and `parent` is the
    /// server's id of the folder above (the root's, for a folder at the top): the caller knows
    /// which are which.
    pub changed: Vec<GraphFolder>,
    /// The ids of the folders deleted.
    pub deleted: Vec<String>,
    /// How many folders were passed over for not being mail folders, or for not being readable.
    pub skipped: usize,
    /// The id of each of those and of the folder above it, each empty when it couldn't be read. The
    /// server still has the folder, so one to be deleted isn't taken for gone; and it isn't shown here
    /// and may hold mail, or a mail folder, so one above it isn't deleted with it (AU3-H7, #3141).
    pub passed_over: Vec<(String, String)>,
    /// Where those of them lie that are mail folders that couldn't be read: the server's id of the
    /// folder above each, empty when that couldn't be read either.
    pub unreadable: Vec<String>,
    /// Every folder the answer names, in its order, as one may be named again (#3189): the id, and the folder
    /// above it with whether it is a mail folder, read or not (`None`: deleted). An id that couldn't be read
    /// is empty.
    pub order: Vec<(String, Option<(String, bool)>)>,
}

impl std::fmt::Debug for HierarchyPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HierarchyPage")
            .field("last", &self.last)
            .field("changed", &self.changed.len())
            .field("deleted", &self.deleted.len())
            .field("skipped", &self.skipped)
            .field("unreadable", &self.unreadable.len())
            .finish()
    }
}

impl HierarchyPage {
    /// Passes over a folder, a `mail` folder that couldn't be read or one that isn't a mail folder.
    fn pass_over(&mut self, id: Option<String>, parent: Option<String>, mail: bool) {
        let (id, parent) = (id.unwrap_or_default(), parent.unwrap_or_default());
        self.skipped = self.skipped.saturating_add(1);
        self.order.push((id.clone(), Some((parent.clone(), mail))));
        if mail {
            self.unreadable.push(parent.clone());
        }
        self.passed_over.push((id, parent));
    }
}

impl SyncFolderHierarchy {
    /// Reads from `state` (the server's; empty to begin).
    pub fn new(state: &str) -> Self {
        Self { state: state.to_owned(), store: Store::Primary }
    }

    /// The folders of `store` instead (the mailbox's, unless told): its own top of the mail, and
    /// a state of its own.
    #[must_use]
    pub fn in_store(mut self, store: Store) -> Self {
        self.store = store;
        self
    }

    /// The operation as the schema has it: `FolderShape`, `SyncFolderId`, `SyncState`.
    pub fn element(&self) -> Element {
        // (The class is asked for by name: some servers leave it out of the Default shape, and a
        // folder with none would be taken for a folder of mail. So is the folder above: Exchange
        // leaves it out of the Default shape, and without it every folder is at the top.)
        let field = |uri: &str| Element::new("t:FieldURI").attr("FieldURI", uri);
        let shape = Element::new("m:FolderShape")
            .child(Element::new("t:BaseShape").text("Default"))
            .child(Element::new("t:AdditionalProperties").child(field("folder:FolderClass")).child(field("folder:ParentFolderId")));
        let root = Element::new("m:SyncFolderId").child(Element::new("t:DistinguishedFolderId").attr("Id", self.store.message_root().as_str()));
        let mut operation = Element::new("m:SyncFolderHierarchy").child(shape).child(root);
        if !self.state.is_empty() {
            operation = operation.child(Element::new("m:SyncState").text(&self.state));
        }
        operation
    }

    /// The server's answer. A state the server no longer knows is [`Error::Server`] of
    /// `InvalidSyncState`: the caller reads afresh.
    pub fn answer(&self, reply: &Reply) -> Result<HierarchyPage, Error> {
        let messages = reply.messages("SyncFolderHierarchy")?;
        let [message] = messages.as_slice() else { return Err(Error::Unexpected) };
        let node = message.ok()?;
        let state = node.child_in(MESSAGES, "SyncState").map(|n| n.text.trim().to_owned()).filter(|s| !s.is_empty()).ok_or(Error::Unexpected)?;
        // (Absent, the server is taken to have no more to say, but see `HierarchyPage::reach`.)
        // (Present, it is an `xs:boolean`, #3001, whose white space collapses, so spaces around it
        // are trimmed; its letter case is ignored, as a leniency. Only `true` or `1` ends the list:
        // `false`, `0` and any other text say more pages follow. A list cut short would let a read
        // afresh take away here, and the check before a folder is deleted for good miss, what its
        // later pages hold; one read on stops at its caller's most pages.)
        let last = node.child_in(MESSAGES, "IncludesLastFolderInRange").is_none_or(|n| {
            let flag = n.text.trim();
            flag == "1" || flag.eq_ignore_ascii_case("true")
        });
        let reach = Reach::of(message, "IncludesLastFolderInRange", last, state == self.state);
        let mut page = HierarchyPage { state, last, reach, ..HierarchyPage::default() };
        let Some(changes) = node.child_in(MESSAGES, "Changes") else { return Ok(page) };
        for change in changes.children.iter().filter(|c| *c.namespace == *TYPES) {
            if page.changed.len().saturating_add(page.deleted.len()).saturating_add(page.skipped) >= MAX_FOLDERS {
                return Err(Error::Unexpected);
            }
            match change.name.as_str() {
                "Create" | "Update" => match read_folder(change) {
                    Read::Folder(folder) => {
                        page.order.push((folder.id.clone(), Some((folder.parent.clone(), true))));
                        page.changed.push(folder);
                    }
                    Read::Other { id, parent } => page.pass_over(id, parent, false),
                    Read::Unreadable { id, parent } => page.pass_over(id, parent, true),
                },
                "Delete" => {
                    if let Some(id) = change.child_in(TYPES, "FolderId").and_then(|id| id.attribute("Id")).filter(|id| valid_id(id)) {
                        page.order.push((id.to_owned(), None));
                        page.deleted.push(id.to_owned());
                    }
                }
                // (A kind of change this program doesn't know.)
                _ => page.reach = Reach::Unread,
            }
        }
        Ok(page)
    }
}

/// What a `Create` or `Update` holds.
enum Read {
    /// A mail folder that can be taken in.
    Folder(GraphFolder),
    /// No folder of mail (a calendar, contacts, tasks or search folder), with its `id` and in the
    /// folder `parent` when those could be read.
    Other { id: Option<String>, parent: Option<String> },
    /// A folder of mail that can't be taken in (no usable id or name), with its `id` and in the
    /// folder `parent` when those could be read. Or nothing that can be read: it may be one (#3189).
    Unreadable { id: Option<String>, parent: Option<String> },
}

/// The folder in a `Create` or `Update`, when it is a mail folder that can be taken in.
fn read_folder(change: &Node) -> Read {
    let Some(folder) = change.children.iter().find(|child| *child.namespace == *TYPES) else { return Read::Unreadable { id: None, parent: None } };
    let id_of = |name: &str| folder.child_in(TYPES, name).and_then(|n| n.attribute("Id")).and_then(FolderId::new).map(|id| id.as_str().to_owned());
    let (id, parent) = (id_of("FolderId"), id_of("ParentFolderId"));
    // A calendar, contacts, tasks or search folder is no folder of mail, whatever class it says
    // (or doesn't: Grommunio's listing gave none without being asked).
    if ["CalendarFolder", "ContactsFolder", "TasksFolder", "SearchFolder"].contains(&&*folder.name) {
        return Read::Other { id, parent };
    }
    let class = folder.child_in(TYPES, "FolderClass").map_or("", |c| c.text.trim());
    // (A folder without a class is a plain folder of mail; `IPF.Note.*` are its kinds.)
    if !(class.is_empty() || class == "IPF.Note" || class.starts_with("IPF.Note.")) {
        return Read::Other { id, parent };
    }
    let unreadable = || Read::Unreadable { id: id.clone(), parent: parent.clone() };
    let Some(own_id) = id.clone() else {
        return unreadable();
    };
    // (As every server's folder name is kept, #454: a line break or a tab parts words, another
    // control character goes, and one of nothing that shows is "Folder".)
    let Some(own) = folder.child_in(TYPES, "DisplayName").map(|n| n.text.as_str()) else {
        return unreadable();
    };
    let Some(name) = listed_folder_name(own) else {
        return unreadable();
    };
    let name_cleaned = name != own;
    let count = |name: &str| folder.child_in(TYPES, name).and_then(|n| n.text.trim().parse::<u32>().ok());
    let (total, unread) = (count("TotalCount"), count("UnreadCount"));
    Read::Folder(GraphFolder {
        id: own_id,
        parent: parent.unwrap_or_default(),
        name,
        kind: FolderKind::Custom,
        total: total.unwrap_or(0),
        unread: unread.unwrap_or(0),
        counted: total.is_some() && unread.is_some(),
        well_known: false,
        name_cleaned,
    })
}

#[cfg(test)]
#[path = "hierarchy_tests.rs"]
pub(crate) mod hierarchy_tests;

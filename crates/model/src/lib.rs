// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MailCraft's data model: everything a mailbox holds, and the primitives that edit it.
//!
//! A [`Mailbox`] owns accounts, folders, messages, contacts, calendars, events, tasks, categories,
//! rules and signatures. Items are `Arc`-shared, so a clone of the mailbox (an undo snapshot) is
//! cheap. Nothing here does I/O: file formats live in `mailcraft-mime`, `-ical` and `-vcard`,
//! servers in `mailcraft-proto`.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod accounts;
mod address;
mod archive;
pub mod auth_results;
pub mod auto_replies;
pub mod brands;
mod calendar;
pub mod chunk_follower;
#[cfg(test)]
mod chunk_follower_tests;
pub mod confusables;
mod contact;
pub mod contact_sync;
#[cfg(test)]
mod contact_sync_tests;
pub mod dav;
pub mod dav_down;
mod dav_find;
mod dav_own;
mod dav_server;
pub mod device_limits;
#[cfg(test)]
mod device_limits_tests;
pub mod digital_signature;
pub mod encrypting;
mod ews_server;
mod feed;
pub mod gmail;
pub mod headers;
mod jmap_server;
mod junk;
<<<<<<< HEAD
pub mod keep;
=======
pub mod keywords;
#[cfg(test)]
mod keywords_tests;
pub mod link_rules;
>>>>>>> upstream/main
pub mod load_limit;
mod mailbox;
mod message;
pub mod messages;
#[cfg(test)]
mod messages_tests;
mod note;
<<<<<<< HEAD
// Proddyt Labs fork: what the Google Keep types show of a sign-in.
#[cfg(test)]
mod keep_tests;
=======
pub mod oauth;
>>>>>>> upstream/main
mod offline;
pub mod organisation;
pub mod outlook_colors;
pub mod pictures;
pub mod pop;
pub mod protected;
pub mod provider;
pub mod public_keys;
pub mod remote;
pub mod remote_reminders;
pub mod remote_rules;
pub mod remote_tasks;
pub mod report;
#[cfg(test)]
mod report_tests;
pub mod rich;
mod rule;
pub mod search;
mod second_copies;
pub mod secret;
pub mod send_warnings;
pub mod sender_warnings;
pub mod senders;
#[cfg(test)]
mod senders_tests;
pub mod shown;
mod sign_in_wait;
pub mod signature;
pub mod signing;
#[cfg(test)]
mod signing_tests;
pub mod subscription;
pub mod sync;
mod task;
pub mod thread_index;
pub mod unsubscribe;
pub mod update;
pub mod words;
#[cfg(test)]
mod words_found_tests;
mod zimbra_server;
pub mod zoned;

use serde::{Deserialize, Serialize};

pub use accounts::AccountRow;
pub use address::{
    Address, MAX_ADDRESS, format_list, format_list_capped, is_valid_email, mail_address, mailbox_address, shown_list_capped, shown_whole_address,
};
pub use calendar::{
    Attendee, Calendar, CalendarOwner, Event, Freq, ListedTwice, MAX_JOIN_LINK, MAX_OPENED_CALENDARS, Occurrence, OnlineMeeting, OnlineProvider,
    OpenedCalendar, Proposal, Recurrence, Response, ResponseOptions, Rights, ShowAs,
};
<<<<<<< HEAD
pub use contact::{Contact, ContactKey, KeyKind, Labeled, PostalAddress};
pub use ews_server::{EwsServer, is_exchange_online, is_microsoft_domain, is_within};
pub use feed::{
    FEED_EVERY_SECS, FeedUrlError, MAX_FEED_ERROR, MAX_FEED_EVENTS, MAX_FEED_URL, MAX_FEEDS, Subscription, check_feed_url, is_private_address,
};
=======
pub use contact::{Contact, ContactKey, ContactPicture, KeyKind, Labeled, PostalAddress, full_name, without_tel};
pub use dav_down::{
    DavAsk, DavAskCollection, DavCalendar, DavChange, DavCreate, DavCreated, DavDelete, DavDeleted, DavDownload, DavGone, DavKnown, DavListing,
    DavProblem, DavPut, DavPutOver, DavRead, DavReadState, DavUpdate, DavUpdated, DavWrite, DavWriteKind, DavWriteResult, DavWritten,
};
pub use dav_find::{DavFindFailure, DavFindQuestion, DavFound};
pub use dav_own::DavOwn;
pub use dav_server::{DavCollectionState, DavSaid, DavServer, origin_of};
pub use device_limits::{DeviceLimits, PHONE_DEFAULTS, PHONE_DOWNLOAD, PHONE_KEEP, PHONE_STORAGE};
pub use ews_server::{EwsServer, is_exchange_online, is_google_host, is_microsoft_domain, is_microsoft_or_google_host, is_within};
>>>>>>> upstream/main
pub use gmail::{GmailCategory, is_gmail_host};
pub use headers::{HeaderBlock, HeaderLine};
pub use jmap_server::{JmapServer, MAX_JMAP_ID, is_jmap_id};
pub use junk::{Added, JunkList, JunkLists, MAX_JUNK_ENTRIES, junk_entry, junk_key};
pub use keep::{KeepLabel, KeepLink, KeepState, NoteFields, NoteItem, Secret};
pub use load_limit::{MIN_ITEM_BYTES, from_json};
pub use mailbox::{
    Account, AccountKind, AsWritten, BETWEEN_MAILBOXES, CAME_WITH_FILE, COPY_INTO_ARCHIVE, COPY_INTO_OUTBOX, COPY_OUT_OF_ARCHIVE, CameFrom, Category,
    DRAFT_CAME_WITH_FILE, DRAFT_MOVED_INTO_OUTBOX, DRAFT_WAITED, Directory, DownloadInFull, FOLDERS_NOT_DELETED_YET, FOLDERS_STAY_YET, Folder,
    FolderCounts, FolderKind, FollowUp, FollowUpsSettled, FromFile, GREY_CATEGORY, GoaAccount, GraphSwitch, HELD_BEFORE, HELD_SHOWN, HOLDS_ONLY,
    HeldAct, HeldChange, HeldEvent, HeldGroup, HeldKind, IMPORTED, INTO_ARCHIVE, INTO_OUTBOX, ImapStatus, KeptSnooze, MAX_CATEGORIES,
    MAX_FOLDER_DEPTH, MAX_FOLDERS, MAX_FOLLOW_UP_AHEAD, MAX_MADE_CATEGORIES, MAX_RULES, MAX_SEARCH_FAVORITES, MAX_SEARCH_QUERY,
    MAX_SENT_COPIES_UNWANTED, MAX_SHARED, MAX_SNOOZE_AHEAD, MAX_SNOOZE_REFUSALS, MOVED_INTO_OUTBOX, MailIdentity, Mailbox, OAuth, OAuthProvider,
    ONLY_SERVER_FOLDERS, PALETTE, Pending, PendingFollowUp, Queued, Quota, SENT_COPY_UNWANTED_KEPT, SearchFavorite, Security, Server,
    ServerFavorites, ServerFolder, Settled, Snooze, UNREADABLE_HELD, WAITED, came_by, came_said, categories_read_only_text, category_key,
    held_for_moving_in, lead_rank, leads, sort_as_listed,
};
pub use mailcraft_time as time;
pub use message::{
    Answers, Attachment, Body, ContentRef, FlagStatus, Importance, KeptBody, KeptSignature, Listed, MAX_HIDDEN_TEXT, MAX_ORIGINAL, MAX_ORIGINALS,
    MAX_READ_HEADER, MeetingMail, Message, NOT_DOWNLOADED, NOT_DOWNLOADED_NOTE, ORIGINAL_PATIENCE, ORIGINAL_TRIES, Original, PREVIEW_CHARS,
    RETURNED_LISTINGS, SealedListing, Sensitivity, normalize_subject, size_label, size_label_in, text_hash,
};
pub use messages::Messages;
pub use note::{JournalEntry, Note};
pub use oauth::{ClientAuth, OAuthDefaults, SaslChoice};
pub use offline::{KeepOffline, MAX_IMAP_MESSAGE, OfflineWindow};
pub use outlook_colors::preset_category_color;
pub use remote::{AccountChoice, Origin};
pub use rich::{RichBody, RichText};
pub use rule::{
    Action, Condition, FlagDue, Keep, MAX_RULE_FILES, MAX_RULE_GONE, MAX_WORD, MAX_WORDS_EACH, Marks, Matching, RULE_PERIOD, RULE_WORK, Rule,
    RuleClock, RuleGone, RulePart, RuleParts, RuleWaiting, RuleWork, RulesWaiting, ServerRule, Words, fold_exceptions, said, same_conditions,
    same_word,
};
pub use second_copies::{CopyPart, bare_words, second_copies};
pub use senders::{MAX_SENDER_ADDRESSES, SenderAddress, SenderKind, SenderProblem, clean_sender_addresses, sender_state};
pub use sign_in_wait::{MOST_WAIT, SignInWait, wait_after as sign_in_wait_after};
pub use signature::Signature;
<<<<<<< HEAD
pub use task::{
    LocalTasks, MAX_TASK_GONE, STATUS_CATEGORIES, STATUS_CLOSED, STATUS_IN_PROGRESS, STATUS_TO_DO, SharedTaskList, SharedTaskLists, Task, TaskFields,
    TaskGone, TaskPatch, is_status_category,
};
pub use thread_index::{ThreadIndex, ThreadKey};
=======
pub use task::{LocalTasks, MAX_TASK_GONE, SharedTaskList, SharedTaskLists, Task, TaskFields, TaskGone, TaskPatch, TaskRepeat};
pub use thread_index::{Joined, ThreadIndex, ThreadKey};
pub use zimbra_server::ZimbraServer;
>>>>>>> upstream/main

/// An item's identity inside one mailbox. 0 means "not assigned yet".
pub type Id = u64;

/// Longest name a folder, category, rule or signature may have.
pub const MAX_NAME: usize = 120;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ModelError {
    #[error("no {0} with id {1}")]
    NotFound(&'static str, Id),
    #[error("{0}")]
    Invalid(String),
}

/// An sRGB colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// From `#RRGGBB` or `RRGGBB`.
    pub fn parse(s: &str) -> Option<Rgb> {
        let s = s.trim().trim_start_matches('#');
        if s.len() != 6 || !s.is_ascii() {
            return None;
        }
        let p = |i: usize| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
        Some(Rgb(p(0)?, p(2)?, p(4)?))
    }

    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

/// A name as it is kept, of a folder, calendar, rule or signature, typed here, read from a file
/// or listed by a server that knows it by its id: [`mailcraft_names::incoming`] at [`MAX_NAME`]
/// (one line, without control characters or characters that show nothing, trimmed); `None` when
/// nothing is left. A category's name keeps its server's spelling instead
/// ([`remote::category_name`]).
pub fn clean_name(s: &str) -> Option<String> {
    mailcraft_names::incoming(s, MAX_NAME)
}

/// A name a server gives a folder it knows by its id, as it is kept: [`clean_name`]'s, or
/// `Folder` when nothing of it shows (a folder its owner named with characters that show nothing
/// is still one, and the server's list is whole with it). `None` when it was nothing but white
/// space and control characters.
pub fn listed_folder_name(name: &str) -> Option<String> {
    clean_name(name).or_else(|| name.chars().any(|c| !c.is_whitespace() && !c.is_control()).then(|| FolderKind::Custom.default_name().to_string()))
}

/// For leaving an id out of what is written when there is none.
pub(crate) fn is_zero_id(id: &Id) -> bool {
    *id == 0
}

/// Case-insensitive "contains", for search and rules.
pub fn contains_ci(haystack: &str, needle: &str) -> bool {
    needle.is_empty() || haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Bytes as base64 text in JSON.
pub(crate) mod b64 {
    use std::sync::Arc;

    use serde::{Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Arc<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&mailcraft_charset::base64::STANDARD.encode(v.as_slice()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Vec<u8>>, D::Error> {
        let text = String::deserialize(d)?;
        mailcraft_charset::base64::STANDARD.decode(text.trim()).map(Arc::new).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod account_categories_tests;
#[cfg(test)]
mod account_color_tests;
#[cfg(test)]
mod account_order_tests;
#[cfg(test)]
mod accounts_tests;
#[cfg(test)]
mod archive_tests;
#[cfg(test)]
mod auth_results_tests;
#[cfg(test)]
mod auth_summary_tests;
#[cfg(test)]
mod auto_replies_tests;
#[cfg(test)]
mod calendar_rights_tests;
#[cfg(test)]
mod clean_name_tests;
#[cfg(test)]
mod clear_markers_tests;
#[cfg(test)]
mod contact_key_tests;
#[cfg(test)]
<<<<<<< HEAD
mod feed_tests;
=======
mod default_account_tests;
#[cfg(test)]
mod folder_order_tests;
#[cfg(test)]
mod folder_tree_tests;
#[cfg(test)]
mod gmail_labels_tests;
>>>>>>> upstream/main
#[cfg(test)]
mod gmail_tests;
#[cfg(test)]
mod headers_tests;
#[cfg(test)]
mod hidden_text_tests;
#[cfg(test)]
mod junk_tests;
#[cfg(test)]
mod load_limit_tests;
#[cfg(test)]
mod mailbox_tests;
#[cfg(test)]
mod original_tests;
#[cfg(test)]
mod pictures_tests;
#[cfg(test)]
mod pop_tests;
#[cfg(test)]
mod public_keys_tests;
#[cfg(test)]
mod recurrence_tests;
#[cfg(test)]
mod relay_without_sign_in_tests;
#[cfg(test)]
mod rule_categories_tests;
#[cfg(test)]
mod rule_tests;
#[cfg(test)]
mod rules_waiting_tests;
#[cfg(test)]
mod search_advanced_tests;
#[cfg(test)]
mod search_dates_tests;
#[cfg(test)]
mod search_people_tests;
#[cfg(test)]
mod search_quotes_tests;
#[cfg(test)]
mod search_suggest_tests;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod send_warnings_tests;
#[cfg(test)]
mod sender_warnings_tests;
#[cfg(test)]
mod shown_hidden_tests;
#[cfg(test)]
mod shown_ids_tokenizer_tests;
#[cfg(test)]
mod shown_tests;
#[cfg(test)]
mod snooze_tests;
#[cfg(test)]
mod unsubscribe_tests;
#[cfg(test)]
mod well_known_folder_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_and_names() {
        assert_eq!(Rgb::parse("#3B5BDB"), Some(Rgb(0x3B, 0x5B, 0xDB)));
        assert_eq!(Rgb::parse("3b5bdb").map(Rgb::hex).as_deref(), Some("#3B5BDB"));
        assert_eq!(Rgb::parse("#12345"), None);
        assert_eq!(Rgb::parse("#12345é"), None);
        assert_eq!(clean_name("  Pro\u{7}jects \n").as_deref(), Some("Projects"));
        assert_eq!(clean_name(" \t "), None);
        assert_eq!(clean_name(&"x".repeat(500)).map(|s| s.len()), Some(MAX_NAME));
        assert!(contains_ci("Quarterly REPORT", "report"));
        assert!(!contains_ci("Quarterly", "report"));
    }
}
#[cfg(test)]
mod address_tests;

#[cfg(test)]
mod auth_verdict_tests;

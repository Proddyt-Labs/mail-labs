// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MailCraft's egui front end: an Outlook-style window (title bar with Quick Access Toolbar and
//! search, ribbon, module bar, folder pane, message list, reading pane, calendar, people, tasks,
//! status bar, Backstage, dialogs) over `mailcraft-engine`.
//!
//! The UI is thin: it reads `Session` state and acts through [`MailApp::run`] (command ids), so
//! the ribbon, shortcuts, command search, control channel and MCP all reach the same behaviour.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// An English UI string in the current interface language ([`i18n::t`]).
#[macro_export]
macro_rules! tl {
    ($s:expr) => {
        $crate::i18n::t($s)
    };
}

/// An English UI string in a context, in the current interface language: `tlc!("folder",
/// "Archive")` is the folder where `tl!("Archive")` is the command ([`i18n::tc`]). Both are
/// literals, so `cargo xtask i18n` finds them.
#[macro_export]
macro_rules! tlc {
    ($context:expr, $s:expr) => {
        $crate::i18n::tc($context, $s)
    };
}

/// A count in the current interface language: `tln!(n, "{n} message", "{n} messages")` picks the
/// form the language's plural rule gives `n` and fills in `{n}` ([`i18n::tn`]). Both English forms
/// are literals, so `cargo xtask i18n` finds them.
#[macro_export]
macro_rules! tln {
    ($n:expr, $one:expr, $other:expr) => {
        $crate::i18n::tn($crate::i18n::Count::count($n), $one, $other)
    };
}

/// An English UI string that reaches `tl!` later, through a variable: a label in a table, a
/// constant, the reason a check gives. It is the literal itself; the mark is for `cargo xtask
/// i18n`, which finds it as it finds `tl!("…")` (a bare literal there would never be translated).
#[macro_export]
macro_rules! tl_later {
    ($s:literal) => {
        $s
    };
}

#[cfg(test)]
mod accent_custom_tests;
#[cfg(test)]
mod account_card_tests;
mod account_setup;
pub mod address_book;
mod advanced_search;
#[cfg(test)]
mod agent_answers_tests;
#[cfg(test)]
mod agent_calendar_server_tests;
pub mod agent_gate;
#[cfg(test)]
mod agent_gate_binding_tests;
#[cfg(test)]
mod agent_gate_tests;
#[cfg(test)]
mod agent_held_tests;
#[cfg(test)]
mod agent_leaves_tests;
#[cfg(test)]
mod agent_names_tests;
mod agent_pages;
#[cfg(test)]
mod agent_pages_tests;
#[cfg(test)]
mod agent_params_tests;
#[cfg(test)]
mod agent_questions_tests;
#[cfg(test)]
mod agent_send_tests;
mod agent_settings;
#[cfg(test)]
mod agent_settings_tests;
pub(crate) mod agent_takes;
#[cfg(test)]
mod agent_takes_tests;
#[cfg(test)]
mod agent_undo_tests;
pub mod alerts;
pub mod approval;
mod attached_files;
#[cfg(test)]
mod attachment_menu_tests;
mod attachment_open;
#[cfg(test)]
mod attachment_preview_rtl_tests;
#[cfg(test)]
mod control_trail_tests;
#[cfg(test)]
mod keep_pictures_tests;
#[cfg(test)]
mod open_with_tests;
#[cfg(test)]
mod refused_documents_tests;
#[cfg(test)]
mod rtl_dialogs_tests;
#[cfg(test)]
mod rtl_tests;
pub use attachment_open::{no_kind_teller_text, sandbox_kind_text};
pub mod attachment_preview;
pub mod auto_replies;
#[cfg(test)]
mod auto_replies_ews_tests;
#[cfg(test)]
mod auto_replies_tests;
pub mod backstage;
#[cfg(test)]
mod backstage_exit_tests;
#[cfg(test)]
mod calendar_clipboard_wiring_tests;
mod calendar_sync;
pub mod calendar_view;
mod categories_on_server;
pub mod category_sync;
#[cfg(test)]
mod category_sync_tests;
pub mod check_names;
#[cfg(test)]
mod check_names_tests;
pub mod chrome;
mod clicks;
#[cfg(test)]
mod clicks_tests;
#[cfg(test)]
mod client_secret_store_tests;
pub mod close_to_tray;
#[cfg(test)]
mod close_to_tray_tests;
pub mod compose;
#[cfg(test)]
mod confirm_ids_tests;
mod contact_pictures;
pub mod control;
mod control_leaving;
#[cfg(test)]
mod control_leaving_tests;
#[cfg(test)]
mod copy_to_folder_tests;
pub mod credits;
pub mod data_removal;
pub mod date_picker;
pub mod dates;
mod dav_answers;
#[cfg(test)]
mod dav_answers_tests;
mod dav_contacts_job;
#[cfg(test)]
mod dav_contacts_job_tests;
pub mod dav_find;
mod dav_job;
#[cfg(test)]
mod dav_job_tests;
mod dav_password_ask;
#[cfg(test)]
mod dav_password_ask_tests;
#[cfg(test)]
mod dav_runs_tests;
mod dav_secret_read;
#[cfg(test)]
mod dav_secret_read_tests;
#[cfg(test)]
mod dav_secrets_tests;
#[cfg(test)]
mod dav_send_question_tests;
mod dav_settings;
#[cfg(test)]
mod dav_settings_tests;
pub mod decrypting;
#[cfg(test)]
mod dialog_focus_tests;
#[cfg(test)]
mod dialog_report_tests;
#[cfg(test)]
mod dialog_scrim_tests;
#[cfg(test)]
mod dialog_size_tests;
pub mod dialogs;
pub mod digital_signatures;
#[cfg(test)]
mod dock_badge_tests;
#[cfg(test)]
mod draft_continue_tests;
#[cfg(test)]
mod draft_copy_tests;
#[cfg(test)]
mod draft_selection_tests;
#[cfg(not(target_arch = "wasm32"))]
pub mod drag_out;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod drag_out_tests;
mod drag_pointer;
#[cfg(test)]
mod drag_pointer_tests;
#[cfg(test)]
mod empty_folder_tests;
pub mod encryption;
#[cfg(test)]
mod encryption_tests;
pub mod ews_calendar;
mod ews_folder_look;
#[cfg(test)]
mod ews_frame_tests;
#[cfg(test)]
mod ews_info_tests;
pub mod ews_mail;
mod ews_push_lane;
#[cfg(test)]
mod ews_push_lane_gate_tests;
#[cfg(test)]
mod ews_push_lane_tests;
#[cfg(test)]
mod ews_run_problems_tests;
#[cfg(test)]
mod ews_send_while_reading_tests;
pub mod ews_setup;
#[cfg(test)]
mod ews_sign_in_again_tests;
pub mod favorites_sync;
mod feed_sync;
#[cfg(test)]
mod feed_sync_tests;
#[cfg(test)]
mod field_drag_tests;
mod file_names;
pub mod files;
mod find_replace;
mod folder_properties;
#[cfg(test)]
mod folder_search_tests;
mod folder_tree;
#[cfg(test)]
mod folder_tree_tests;
mod follow_up_tick;
mod font_index;
#[cfg(test)]
mod foreign_sign_in_tests;
#[cfg_attr(target_arch = "wasm32", path = "mailbox_encryption_none.rs")]
pub mod mailbox_encryption;
#[cfg(test)]
mod permanent_question_tests;
pub mod run_stop;
mod signature_checks;
pub mod signature_files;

#[cfg(test)]
mod attached_window_tests;
#[cfg(test)]
mod compose_signing_tests;
#[cfg(test)]
mod dates_numeric_tests;
#[cfg(test)]
mod folders_view_tests;
/// The fonts of this computer that text is drawn in: what a message asks for and what the
/// composer offers, the index of what is installed and the faces read for it.
pub(crate) mod fonts;
pub mod forms;
#[cfg(test)]
#[path = "forms_date_tests.rs"]
mod forms_date_tests;
#[cfg(test)]
mod frame_bench_tests;
mod gmail_move;
#[cfg(test)]
mod gmail_move_tests;
mod gmail_tabs;
#[cfg(test)]
mod gmail_tabs_tests;
pub mod gnome_accounts;
#[cfg(test)]
#[path = "google_credential_security_tests.rs"]
mod google_credential_security_tests;
#[cfg(test)]
mod google_registration_tests;
mod google_revoke;
#[cfg(test)]
mod google_revoke_tests;
pub mod graph_fetch;
mod graph_switch;
#[cfg(test)]
mod group_heading_tests;
#[cfg(test)]
mod host_said_tests;
pub mod i18n;
pub mod icons;
mod idle_watch;
#[cfg(not(target_arch = "wasm32"))]
pub mod import_mbox;
pub mod import_pst;
pub mod import_tree;
mod inbox_pass;
pub mod jmap_mail;
#[cfg(test)]
mod job_replacement_tests;
mod job_sign_in;
#[cfg(test)]
mod job_sign_in_store_tests;
#[cfg(test)]
mod job_sign_in_tests;
mod jobs;
mod keep_offline;
pub mod kept_unsaved;
#[cfg(test)]
mod key_chain_tests;
#[cfg(test)]
mod key_set_tests;
pub mod keys;
#[cfg(test)]
mod label_columns_tests;
#[cfg(test)]
#[path = "late_work_tests.rs"]
mod late_work_tests;
#[cfg(test)]
mod leave_message_tests;
mod leaving;
#[cfg(test)]
mod leaving_tests;
mod left_out;
#[cfg(test)]
mod left_out_tests;
mod links;
#[cfg(test)]
mod list_keys_tests;
#[cfg(test)]
mod list_rearrange_tests;
pub mod mail_view;
mod meeting_dialogs;
pub mod menubar;
mod merge_contacts;
mod microsoft_removed;
#[cfg(test)]
mod module_foot_tests;
mod module_window;
pub mod motion;
#[cfg(test)]
mod motion_tests;
mod move_contacts;
mod move_items;
#[cfg(test)]
mod move_items_tests;
pub mod nav;
<<<<<<< HEAD
// Proddyt Labs fork: the Notes module (Google Keep's notes and those from a .pst file).
mod notes_view;
=======
mod of_the_mailbox;
#[cfg(test)]
mod of_the_mailbox_tests;
#[cfg(test)]
mod old_sign_ins_tests;
>>>>>>> upstream/main
#[cfg(test)]
mod on_top_tests;
mod open_shared;
#[cfg(test)]
mod open_shared_tests;
mod opened_message;
#[cfg(test)]
mod opened_message_tests;
pub mod opening;
mod organisation;
pub mod out_of_sight;
#[cfg(test)]
mod out_of_sight_tests;
pub mod own_keys;
#[cfg(test)]
#[path = "own_provider_revoke_tests.rs"]
mod own_provider_revoke_tests;
#[cfg(not(target_arch = "wasm32"))]
pub mod own_temp;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod own_temp_tests;
#[cfg(test)]
mod password_kept_tests;
#[cfg(test)]
mod password_user_tests;
pub mod paste_keys;
pub mod people_view;
mod pick_item;
#[cfg(test)]
mod pick_item_tests;
pub mod platform;
#[cfg(test)]
mod platform_tests;
pub mod printing;
#[cfg(test)]
mod printing_tests;
mod private_settings;
mod problem_log;
mod raised;
#[cfg(test)]
mod raised_tests;
mod read_delay;
#[cfg(test)]
mod read_delay_pane_tests;
pub mod reading;
mod recent_attachments;
mod reminder_dialog;
mod reminders;
mod report_problem;
pub mod ribbon;
#[cfg(test)]
mod ribbon_field_tests;
#[cfg(test)]
mod ribbon_font_tests;
pub mod rtl;
pub mod rule_sync;
#[cfg(test)]
mod rule_sync_tests;
#[cfg(test)]
mod saved_search_count_tests;
pub mod scheduling;
mod search_marks;
#[cfg(test)]
mod search_marks_tests;
mod search_pills;
#[cfg(test)]
mod search_pills_tests;
#[cfg(test)]
mod search_scope_tests;
mod search_suggest;
mod secret_field;
#[cfg(test)]
mod secret_field_tests;
#[cfg(test)]
mod secret_locked_tests;
mod secret_read;
#[cfg(test)]
#[path = "secret_read_tests.rs"]
mod secret_read_tests;
#[cfg(test)]
#[path = "secrets_binding_tests.rs"]
mod secrets_binding_tests;
#[cfg(test)]
#[path = "secrets_bound_tests.rs"]
mod secrets_bound_tests;
#[cfg(test)]
#[path = "secrets_replaced_tests.rs"]
mod secrets_replaced_tests;
pub mod security;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../engine/src/private_keys_fixtures_tests.rs"]
mod security_fixtures_tests;
#[cfg(test)]
mod security_import_scope_tests;
#[cfg(test)]
mod security_tests;
mod send_later;
mod send_receive;
#[cfg(test)]
mod send_routes_tests;
mod send_warnings;
#[cfg(test)]
mod send_warnings_tests;
mod sender_images;
mod senders;
mod sending;
pub mod server_search;
pub mod server_sync;
#[cfg(test)]
mod server_sync_tests;
pub mod settings_notice;
mod shared_calendars;
#[cfg(test)]
mod shared_calendars_tests;
pub mod shared_in;
#[cfg(test)]
mod shared_in_tests;
mod shared_mailboxes;
mod shared_permission;
#[cfg(test)]
mod shared_permission_tests;
mod sign_in_needed;
#[cfg(test)]
mod sign_in_needed_tests;
#[cfg(test)]
mod signature_close_tests;
#[cfg(test)]
mod signature_link_tests;
#[cfg(test)]
mod signature_rename_tests;
mod signatures;
#[cfg(test)]
mod signatures_tests;
#[cfg(test)]
mod signing_problems_tests;
mod smtp_permission;
#[cfg(test)]
mod smtp_permission_tests;
mod snooze;
#[cfg(test)]
mod snooze_tell_tests;
mod snooze_tick;
pub mod software;
pub mod spelling;
mod spelling_dialog;
#[cfg(test)]
mod spelling_prefs_tests;
mod spelling_subject;
#[cfg(test)]
mod spelling_subject_tests;
pub mod start_view;
#[cfg(test)]
mod start_view_tests;
mod subscribed;
#[cfg(test)]
mod subscribed_tests;
pub mod swipe;
#[cfg(test)]
mod switch_value_tests;
mod symbol;
mod sync_panel;
pub mod task_sync;
// Proddyt Labs fork: the Google Keep jobs and sign-in (see `keep_sync`).
pub mod keep_sync;
#[cfg(test)]
mod keep_sync_tests;
#[cfg(test)]
mod task_sync_tests;
// Proddyt Labs fork: Google Tasks in the window.
#[cfg(test)]
mod google_tasks_sync_tests;
pub mod tasks_view;
<<<<<<< HEAD
// Proddyt Labs fork: Tasks as a board.
mod tasks_board;
#[cfg(test)]
mod tasks_board_tests;
=======
#[cfg(test)]
#[path = "testing_tests.rs"]
mod testing;
>>>>>>> upstream/main
mod text_menu;
#[cfg(test)]
mod text_menu_gesture_tests;
#[cfg(test)]
mod text_menu_tests;
pub mod theme;
#[cfg(test)]
mod theme_choice_tests;
#[cfg(test)]
mod theme_classic_tests;
#[cfg(test)]
mod theme_dark_style_tests;
pub mod touchpad;
#[cfg(test)]
mod touchpad_tests;
pub mod unconfirmed;
#[cfg(test)]
mod unified_restore_tests;
#[cfg(test)]
mod unkept_sign_in_tests;
#[cfg(test)]
mod update_switches_tests;
pub mod updates;
mod upright;
#[cfg(test)]
mod upright_tests;
mod view_source;
#[cfg(test)]
mod view_source_fit_tests;
#[cfg(test)]
mod view_source_route_tests;
#[cfg(test)]
mod view_source_tests;
mod web_gif;
#[cfg(test)]
mod week_start_tests;
pub mod widgets;
#[cfg(test)]
mod window_alt_tests;
pub mod window_geometry;
pub mod window_places;
pub mod windows;
#[cfg(test)]
mod writing_tools_tests;
#[cfg(test)]
mod zimbra_info_tests;
mod zones;

use std::sync::mpsc::Receiver;

use mailcraft_engine::Session;
use mailcraft_engine::sync_driver::SignInFor;
use mailcraft_model::Id;
use mailcraft_model::sync::{SyncPhase, SyncRequest, SyncResult, Tokens};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use approval::{AdminConsentAnswer, AdminConsentRequest};
pub use control::ControlRequest;
pub use dav_job::{DavDone, DavJob};
pub use files::FileDialogRequest;
pub use idle_watch::IdleWatch;
pub use scheduling::{FreeBusyRequest, FreeBusyResult};
pub use settings_notice::SettingsUnread;
pub use subscribed::{SubscriptionDone, SubscriptionJob};
pub use unconfirmed::ConfirmedMailbox;

/// Platform services injected by the host (file dialogs, downloads, servers, storage).
#[derive(Default)]
pub struct Services {
    /// Local system dictionaries for the message composer, when the host provides them.
    pub spelling: Option<spelling::Host>,
    /// The Windows host reads the local Recent Items folder on a worker, only when asked by the owner.
    pub recent_attachments: Option<recent_attachments::Loader>,

    /// Linux: discover public GOA account metadata on the explicit import action, off the UI
    /// thread. Linked accounts resolve their credentials separately during Send/Receive.
    pub gnome_accounts: Option<gnome_accounts::Discover>,
    /// Set by the Linux host after its passive session bus check finishes.
    pub gnome_service_available: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Desktop: the icon and application id of the main window, which every other window of the
    /// system (reminders, messages) takes too.
    pub window_identity: Option<windows::WindowIdentity>,
    /// Desktop: show a native file dialog without blocking the UI thread. The host sends the
    /// picked paths (`None` when cancelled; several only for files to attach, one otherwise)
    /// through the returned channel and wakes the UI; a dropped sender counts as cancelled. The
    /// app shows one dialog at a time ([`files`]).
    pub file_dialog: Option<Box<dyn Fn(FileDialogRequest) -> Receiver<Option<Vec<String>>>>>,
    /// Web: open a file picker; what is picked arrives later through `picked`, each file with
    /// what the picker was opened for (`mailbox`, `import`, `attach`, …) and the message being
    /// written that asked, as given here ([`Delivered::picked`]): the picker's answer is never
    /// taken for another's, however the pickers overlap, and a cancelled one delivers nothing
    /// and leaves nothing behind. Of files to attach, the host reads at most [`files::MOST_ATTACHED`]
    /// of one pick, none larger than a message may carry, and none once the pick would pass
    /// [`files::MOST_ATTACHED_BYTES`]; each left unread is delivered saying why
    /// ([`Delivered::unread`]), and nothing past the caps is ever read.
    pub open_async: Option<Box<dyn Fn(&str, Option<u64>)>>,
    /// Files the picker of `open_async` delivered, each saying what it was picked for.
    pub picked: Option<Inbox>,
    /// Files delivered asynchronously otherwise (dropped in the browser): each goes where its
    /// kind says, to the message with the keyboard, whatever a picker was last opened for.
    pub inbox: Option<Inbox>,
    /// Desktop: open an attachment the owner asked to open with the
    /// system's own program for its kind: the host writes it, under the name given (already
    /// made safe, and made safe again there), into a folder of MailCraft's own that only this
    /// user can read and that is emptied when MailCraft quits, and asks the system to open it.
    /// Only ever called for the owner's own double-click or Open, after the window has refused
    /// programs and scripts and asked about macros. An error means nothing was opened. Absent in
    /// the browser (the file is downloaded instead) and the tests.
    pub open_file: Option<Box<dyn Fn(&str, &[u8]) -> Result<(), String>>>,
    /// Desktop: [`open_file`](Self::open_file), but the system asks the owner which program to open
    /// it with (Open With, #288). Absent where the system has no window for that (the entry is then
    /// left out of the menus), in the browser and in the tests.
    pub open_file_with: Option<Box<dyn Fn(&str, &[u8]) -> Result<(), String>>>,
    pub attachment_preview: Option<attachment_preview::Host>,
    /// Desktop: list the system's printers and send a PDF to one (File › Print, #32). Absent in
    /// the browser and where the host can't print: the PDF then opens in the system's viewer, or
    /// downloads.
    pub print: Option<printing::Host>,
    /// Web: hand bytes to the browser as a download. An error means no download started.
    pub download: Option<Box<dyn Fn(&str, &[u8]) -> Result<(), String>>>,
    /// Web: told whether there are unsaved changes after each pass, for the leave-page guard.
    pub on_dirty: Option<Box<dyn Fn(bool)>>,
    /// Desktop: synchronise with a mail server on a background thread. What it brings arrives
    /// through the channel in pieces as it goes (`SyncResult::partial` on all but the last), and
    /// the host wakes the UI for each. Absent in the browser, which can't open sockets.
    pub sync: Option<Box<dyn Fn(SyncRequest) -> Receiver<SyncResult>>>,
    /// Set to call a Send/Receive off: the host's run stops at the next safe place and says so
    /// in its last piece. Each run takes a flag of its own from it as it starts
    /// ([`run_stop::RunStop::begin`]; an IMAP run's is taken by the host).
    pub sync_cancel: run_stop::RunStop,
    /// Desktop: keep a connection to an IMAP account's server open in IDLE on its Inbox, on a
    /// thread of the host's, and say when mail arrives (#276, [`idle_watch`]). The watch ends when
    /// its flag is set. Absent in the browser, and where the host doesn't listen.
    pub idle: Option<Box<dyn Fn(SyncRequest) -> IdleWatch>>,
    /// Desktop: sign an account's owner in on the provider's own page (OAuth 2.0) on a background
    /// thread: renew quietly with the refresh token when there is one, else open the browser and
    /// wait. The tokens, or why there are none, arrive through the channel and the host wakes the
    /// UI. Absent in the browser.
    pub sign_in: Option<Box<dyn Fn(SignInRequest) -> Receiver<Result<Tokens, String>>>>,
    /// Desktop: revoke a Google refresh or access token at Google (RFC 7009) on a background thread, for a
    /// removed account. The token is given by value, for that one call; `true` comes back once
    /// the grant is gone at Google (or was), `false` for any other end. Absent in the browser.
    pub revoke_google: Option<Box<dyn Fn(String) -> Receiver<bool>>>,
    /// Desktop: what Microsoft Graph does for an account that signs in with Microsoft, on a
    /// background thread: send the Outbox (no "authenticated SMTP" switch stands in its way) and
    /// bring the calendar and the contacts down. Absent in the browser.
    pub graph: Option<Box<dyn Fn(GraphRequest) -> Receiver<GraphResult>>>,
    /// Desktop: fetch messages of a Microsoft account whole on a background thread (R3.2).
    pub graph_fetch: Option<Box<dyn Fn(graph_fetch::GraphFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    /// Desktop: search a Microsoft mailbox on its server, one page, on a background thread
    /// (R6.2: More results on the server, only on the owner's click).
    pub graph_search: Option<Box<dyn Fn(server_search::GraphSearchJob) -> Receiver<mailcraft_model::sync::GraphSearchResult>>>,
    /// Obtain a Graph mail token without downloading mail, for an explicit server read.
    pub graph_mail_access: Option<Box<dyn Fn(mailcraft_host::fetch::Access) -> Receiver<mailcraft_host::fetch::Renewal>>>,
    /// Keep a Microsoft account's tasks in step with Microsoft To Do (#248; [`task_sync`]).
    pub graph_tasks: Option<Box<dyn Fn(task_sync::TasksJob) -> Receiver<task_sync::TasksResult>>>,
    /// Proddyt Labs fork: Google Keep's notes of an account, kept in step both ways ([`keep_sync`]).
    pub keep_sync: Option<Box<dyn Fn(keep_sync::KeepJob) -> Receiver<keep_sync::KeepResult>>>,
    /// Proddyt Labs fork: trade the cookie of Google's sign-in page for a Google Keep master token ([`keep_sync`]).
    pub keep_connect: Option<Box<dyn Fn(keep_sync::KeepConnectJob) -> Receiver<keep_sync::KeepConnectResult>>>,
    /// Keep a Microsoft account's rules on its server (#566; [`rule_sync`]).
    pub graph_rules: Option<Box<dyn Fn(rule_sync::RulesJob) -> Receiver<rule_sync::RulesResult>>>,
    /// Keep a Microsoft account's list of categories in step with its server (#661;
    /// [`category_sync`]).
    pub graph_categories: Option<Box<dyn Fn(category_sync::CategoriesJob) -> Receiver<category_sync::CategoriesResult>>>,
    /// Read and change the automatic replies of a Microsoft account on its server
    /// ([`auto_replies`]): a token of its own, then Graph's mailbox settings. Absent in the
    /// browser: File › Info then has no Automatic Replies.
    pub graph_auto_replies: Option<Box<dyn Fn(auto_replies::AutoRepliesJob) -> Receiver<auto_replies::AutoRepliesResult>>>,
    /// A host that reaches JMAP servers (over `fetch` in the browser, over HTTPS on a thread of its
    /// own on the desktop): run an account kept in step over JMAP (M6) as the job says: connect to
    /// the account's server with the job's secret, take up, send and read what the request asks for
    /// (`mailcraft_jmap::sync_mail`) and hand the run back through the channel in pieces as it goes
    /// (`JmapMailResult::partial` on all but the last), waking the UI for each. Absent where no
    /// host does: a JMAP account then has no Send/Receive ([`jmap_mail`]).
    pub jmap: Option<Box<dyn Fn(jmap_mail::JmapJob) -> Receiver<mailcraft_model::sync::JmapMailResult>>>,
    /// The same host: fetch messages of a JMAP account whole, as `graph_fetch` does for a Microsoft
    /// account (`mailcraft_jmap::fetch::fetch_messages`).
    pub jmap_fetch: Option<Box<dyn Fn(jmap_mail::JmapFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    /// The same host: have the server of a JMAP account that stores every message encrypted fetch a
    /// picture one of its messages has on the web, once the owner asked for that message's pictures
    /// (`mailcraft_jmap::pictures::Proxies`, #1524), so that its sender doesn't see the reader. Such a
    /// message's pictures are asked for here and never of `pictures`: **the host fetches one itself
    /// only when the server's session says it offers no such thing**, and any failure is an answer
    /// without a picture. The bytes, or why there are none, sooner than the window gives up
    /// ([`reading::PICTURE_PATIENCE_MS`]): what the server turned down has to be heard.
    pub jmap_pictures: Option<Box<dyn Fn(jmap_mail::JmapPictureJob) -> Receiver<Result<Vec<u8>, jmap_mail::NoPicture>>>>,
    /// The same host: listen to a JMAP account's event source (RFC 8620 §7.3,
    /// `mailcraft_jmap::push::watch`) as a task of its own, and say when its server has news, as the
    /// IDLE watch of an IMAP account does (#1522, [`idle_watch`]). The watch ends when the job's
    /// `cancel` is set, which is the flag of the [`IdleWatch`] handed back. The job's request names the
    /// account, its address, its session and the kind of its secret alone. Absent where no host does
    /// (the desktop app): the account keeps to its timer.
    pub jmap_push: Option<Box<dyn Fn(jmap_mail::JmapJob) -> IdleWatch>>,
    /// Desktop: read an Exchange server account (#252, E6) as the job says, on a background thread:
    /// sign in to the account's server with the job's password (Basic over TLS, the certificate
    /// trusted as the request says), read what the request asks for (`mailcraft_ews::sync_mail`) and
    /// hand the run back through the channel in pieces (`EwsMailResult::partial` on all but the
    /// last), waking the UI for each. Absent where no host does (the browser): an Exchange server
    /// account then has no Send/Receive ([`ews_mail`]).
    pub ews: Option<Box<dyn Fn(ews_mail::EwsJob) -> Receiver<mailcraft_model::sync::EwsMailResult>>>,
    /// The same host: fetch messages of an Exchange server account whole
    /// (`mailcraft_ews::fetch_messages`), as `graph_fetch` does for a Microsoft account.
    pub ews_fetch: Option<Box<dyn Fn(ews_mail::EwsFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    /// Desktop: fetch messages of an IMAP account whole by their UID (`mailcraft_net::fetch_imap_in`,
    /// #653), those its mail to keep offline left as their headers and preview, on a background
    /// thread, as `graph_fetch` does for a Microsoft account.
    pub imap_fetch: Option<Box<dyn Fn(graph_fetch::ImapFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    /// The same host: look names up in an Exchange server account's address list (#1262,
    /// `mailcraft_ews::Client::resolve_names`, one `ResolveNames` for each name), on a background
    /// thread, waking the UI with the answer. Absent where no host does (the browser): Check
    /// Names then matches the contacts alone ([`check_names`]).
    pub ews_resolve: Option<Box<dyn Fn(check_names::EwsResolveJob) -> Receiver<mailcraft_model::sync::EwsResolveResult>>>,
    /// The same host: read and change an Exchange server account's automatic replies (#2110,
    /// `mailcraft_ews::oof::automatic_replies`: `GetUserOofSettings`, and for a change
    /// `SetUserOofSettings` of what was just read), at the account's own server, with the job's
    /// password, on a background thread. Absent where no host does (the browser): File › Info then
    /// has no Automatic Replies for such an account ([`auto_replies`]).
    pub ews_auto_replies: Option<Box<dyn Fn(auto_replies::EwsAutoRepliesJob) -> Receiver<auto_replies::AutoRepliesResult>>>,
    /// The same host: read an Exchange server account's calendars alone, for the days the owner
    /// went to (`mailcraft_ews::sync_directory` with a calendar-only request, #1274). Absent where
    /// no host does: the calendar is then read at Send/Receive only ([`ews_calendar`]).
    pub ews_calendar: Option<Box<dyn Fn(ews_calendar::EwsCalendarJob) -> Receiver<mailcraft_model::sync::EwsDirectoryResult>>>,
    /// Desktop: set an Exchange server account up on a background thread (#252, E7), once the owner
    /// has pressed Connect and not before: find the server unless its address is given, ask the
    /// owner (through the job's answers) before the sign-in goes to a host outside the domain, and
    /// test the account with one request for the Inbox ([`ews_setup`]). Absent where no host does
    /// (the browser): Add Account then says it can't connect.
    pub ews_setup: Option<Box<dyn Fn(ews_setup::EwsSetupJob) -> Receiver<ews_setup::EwsSetupEvent>>>,
    /// Desktop: the owner's keys that can add a Digital signature, and a smartcard's PIN (#30).
    pub signing: Option<std::sync::Arc<dyn digital_signatures::SigningHost>>,
    /// Desktop: opens an Encrypted message with the owner's keys, on a thread of its own, and
    /// gives back what is in it for the window to hold in memory (#30 part 6). Absent in the
    /// browser and the tests: such a message is then said to need the desktop program.
    pub decrypting: Option<std::sync::Arc<dyn decrypting::DecryptHost>>,
    /// Whether the host holds the credential of this JMAP account itself (a page that signed the
    /// owner in to its server): for such an account the window never asks for a password, and its
    /// jobs go without one. Absent, or false for an account: the owner types it.
    pub jmap_host_credentials: Option<Box<dyn Fn(&mailcraft_model::Account) -> bool>>,
    /// Desktop: find out about a domain on a background thread, so account setup can tell whose
    /// servers an address at a company's own domain uses: its mail exchangers (best first), and,
    /// when they name no provider this program knows, the servers its own records name (its SRV
    /// records, RFC 6186, #1063; what it publishes for mail programs; Mozilla's ISP database,
    /// #1112), for the owner to confirm. Only the domain is given, never the mailbox name.
    pub discover: Option<Box<dyn Fn(String) -> Receiver<Result<mailcraft_model::provider::Discovered, String>>>>,
    /// Desktop: find an own identity provider's sign-in, token and revocation addresses from its
    /// issuer, on a background thread (OpenID Connect Discovery, RFC 8414). Only the issuer's
    /// address goes out; only when the owner presses Discover.
    pub oauth_discover: Option<Box<dyn Fn(String) -> Receiver<Result<OAuthFound, String>>>>,
    /// Desktop: end every sign-in of a removed Microsoft work or school account, on a background
    /// thread: the owner signs in on Microsoft's page, with the account's sign-in settings and as one
    /// of the names given (its address, its sign-in name), for that permission alone. Why it didn't
    /// happen comes back otherwise. Only on the owner's own yes ([`microsoft_removed`]).
    pub end_microsoft_sessions: Option<Box<dyn Fn(mailcraft_model::OAuth, Vec<String>) -> Receiver<Result<(), String>>>>,
    /// Desktop: give an own identity provider a refresh token back (RFC 7009) on a thread of its
    /// own, with the account's sign-in settings and its client secret (empty for none), when the
    /// account is removed. Best effort: nothing waits for it, and nothing it says is shown.
    pub revoke_sign_in: Option<Box<dyn Fn(mailcraft_model::OAuth, String, String)>>,
    /// Desktop: ask the DNS, on a background thread, for the hosts a domain names for
    /// Autodiscover (its `_autodiscover._tcp` SRV record and the alias of `autodiscover.<domain>`),
    /// so account setup can tell an address on an Exchange server from one on an IMAP server.
    /// Only the domain is given, and none of the hosts is asked anything.
    pub lookup_autodiscover: Option<Box<dyn Fn(String) -> Receiver<Result<Vec<String>, String>>>>,
    /// Desktop: try signing in to an account's servers with a secret (a password, or an access
    /// token for an account that signs in on its provider's page) on a background thread, before
    /// the account is added. The third is the outgoing server's own password when it has one of
    /// its own (#1089); `None` means the account's.
    pub test_account: Option<Box<dyn Fn(mailcraft_model::Account, String, Option<String>) -> Receiver<Result<(), mailcraft_i18n::Text>>>>,
    /// Desktop: the operating system's credential store (Windows Credential Manager, the macOS
    /// keychain, the Secret Service on Linux and FreeBSD), where a password or a refresh token is
    /// remembered between runs when the owner wants that. Never the mailbox file, the settings or
    /// a log.
    pub secrets: Option<std::sync::Arc<dyn SecretStore>>,
    /// What the host's threads ask of the window through the desktop's platform, answered every
    /// frame ([`Services::serve_platform`], [`platform::DesktopPlatform`]).
    pub platform_calls: platform::PlatformCalls,
    /// Desktop: the owner's own certificates and keys (#30 R13; [`own_keys`]), on a background
    /// thread: list them where the system keeps them (the Windows certificate store, the macOS
    /// keychain, PKCS#11 tokens, GnuPG), read which OpenPGP keys GnuPG trusts fully, import a
    /// `.p12` or an OpenPGP secret key. Public facts come back, never a key or a passphrase.
    /// Absent in the browser and the tests: signing and decrypting need the desktop program.
    pub own_keys: Option<Box<dyn Fn(own_keys::OwnKeysJob) -> Receiver<own_keys::OwnKeysAnswer>>>,
    /// The application (client) id this build presents to Microsoft when neither the account nor
    /// the settings name one; empty when the build has none.
    pub microsoft_client_id: String,
    /// MailCraft's own Google Desktop OAuth registration, not an account credential.
    pub google_client_id: String,
    /// Desktop registration supplied by the host's build or process environment. Kept in
    /// memory, never in UI preferences; not an owner access or refresh token.
    pub google_client_secret: String,
    /// Desktop: whether the system plays animations (Windows' Animation effects), for
    /// File › Options › Animations › Use system setting (#1183). `None` where the system says
    /// nothing MailCraft reads: animations then play unless the owner turns them off.
    pub animations_enabled: Option<Box<dyn Fn() -> bool>>,
    /// Keep the mailbox where the host stores it (the browser's storage); called a moment after
    /// each change. Desktop saves to the mailbox file instead (see `saver`). The `bool`: the
    /// mailbox was opened from a file and the window holds it back until the owner confirms its
    /// servers, which the host stores with it, so that the next start holds it back too
    /// ([`opening::Arrival::unconfirmed`]); `false` takes that back. Called through
    /// [`opening::write_kept`] alone, which says which it is.
    pub persist: Option<Box<dyn Fn(&[u8], bool) -> Result<(), String>>>,
    /// Web: write the mailbox over the one kept in the browser's storage (one that couldn't be
    /// read, or one another tab keeps or saved), for `ui.replaceStoredMailbox`, the owner's own
    /// choice; with the bytes downloaded first, only while they are still what is stored. Refused
    /// while the window keeps the mailbox as usual. Absent where nothing is kept (`?sample`,
    /// `?empty`). The `bool` as for `persist`.
    pub replace_stored: Option<Box<dyn Fn(&[u8], Option<&[u8]>, bool) -> Result<(), String>>>,
    /// Web: what is kept in the browser's storage now, read afresh, for
    /// `ui.downloadStoredMailbox` (`Ok(None)`: nothing).
    pub stored_text: Option<Box<dyn Fn() -> Result<Option<Vec<u8>>, String>>>,
    /// Web: whether anything is kept in the browser's storage now, without reading it (what
    /// offers a download of it).
    pub stored_present: Option<Box<dyn Fn() -> bool>>,
    /// Web: whether what changes is saved in the browser's storage, or why not (File › Info, the
    /// status bar; nothing is written while it isn't).
    pub stored_state: Option<Box<dyn Fn() -> opening::StoredState>>,
    /// Web: the window put another mailbox in place of its own (File › New, File › Open, one
    /// dropped), with the copy of what was stored the owner downloaded first, checked at the yes
    /// (`None`: none): the browser's storage is never written with it unless that copy is what
    /// this tab last kept there, or the owner replaces what is stored.
    pub stored_swapped: Option<Box<dyn Fn(Option<&[u8]>)>>,
    /// Desktop: write the mailbox file on a background thread, so the window never waits for the
    /// disk. Without one (tests, scripts) the mailbox is saved in place through `file.save`.
    pub saver: Option<Box<dyn mailcraft_engine::io::BackgroundSave>>,
    /// Desktop: write a copy of the mailbox to a file (as one file that holds everything) on a
    /// background thread: the copy kept before an account switches to Microsoft Graph, which can
    /// take a while for a large mailbox. Without one (tests, scripts) the copy is written in
    /// place by `account.graphSwitch`.
    /// (The mailbox's own file, the copy's, and what goes in it.)
    #[allow(clippy::type_complexity)]
    pub write_copy:
        Option<Box<dyn Fn(std::path::PathBuf, std::path::PathBuf, mailcraft_model::Mailbox) -> Receiver<Result<(), mailcraft_i18n::Text>>>>,
    /// Desktop: walk, read and parse a folder of mbox files on a background thread
    /// (`mailcraft_engine::import_tree::load_path`), so that neither the look at it nor the
    /// import holds the window up (#420). The job carries the folder and a shared progress the
    /// window shows and cancels through. Without one (tests, scripts) the window does it in place.
    pub import_tree: Option<Box<dyn Fn(import_tree::TreeJob) -> Receiver<Result<mailcraft_engine::import_tree::Parsed, String>>>>,
    /// Desktop: read a .pst file on a background thread (`mailcraft_engine::import_pst::read_path`,
    /// #815), sending its mail a batch at a time and then the outcome; the window puts each batch
    /// in as it comes and shows and cancels through the job's progress. Without one (tests,
    /// scripts) the window reads the file in place.
    pub import_pst: Option<Box<dyn Fn(import_pst::PstJob) -> Receiver<mailcraft_engine::import_pst::Event>>>,
    /// Desktop: read a mailbox file on a background thread ahead of its taking the place of the
    /// one open (File › Open, a mailbox file dropped or handed over; [`opening`]), counting what
    /// it reads in the progress it is given and stopping when that is cancelled
    /// (`mailcraft_engine::store::open_ahead`). Whether it could be read arrives through the
    /// channel and the host wakes the UI; `file.open` then takes what was read. Absent in the
    /// browser and the tests: `file.open` reads the file there and then.
    pub read_ahead: Option<Box<dyn Fn(std::path::PathBuf, std::sync::Arc<mailcraft_engine::io::OpenProgress>) -> Receiver<Result<(), String>>>>,
    /// Desktop: take the lock of another mailbox file for this window (#517), before the window
    /// opens it or saves to it, keeping the lock of the one open until that one is let go of (the
    /// host then lets go of whichever the window no longer has open). `false`: another MailCraft
    /// has that file open, and the window leaves it alone ([`opening::OPEN_ELSEWHERE`]). Absent in
    /// the browser and the tests, where nothing is locked.
    pub claim_mailbox: Option<Box<dyn Fn(&std::path::Path) -> bool>>,
    /// Desktop: download one picture a message refers to on the web, on a background thread,
    /// once the owner has asked for that message's pictures ([`reading::remote`]). The address
    /// is the message's own choice: the host checks where it leads before going there, takes
    /// only so much and waits only so long (`mailcraft_net::pictures::fetch`). The bytes, or why
    /// there are none, arrive through the channel and the host wakes the UI. Absent in the
    /// browser and the tests: pictures on the web then stay placeholders, and nothing is offered.
    /// The flag says whether the host may look in and keep it in `picture_cache`: never for a
    /// picture of an opened Encrypted message, which is held in memory only (#2413).
    /// An `http://` address is asked for over `https`.
    pub pictures: Option<Box<dyn Fn(String, bool) -> Receiver<Result<Vec<u8>, String>>>>,
    /// Desktop: `pictures` for an `http://` address that `https` didn't bring, by plain `http`. Only
    /// for the pictures of a message the owner said yes to that for (`ui.downloadPicturesUnencrypted`).
    pub pictures_unencrypted: Option<Box<dyn Fn(String, bool) -> Receiver<Result<Vec<u8>, String>>>>,
    /// Desktop: the pictures the host keeps on disk between runs, so that a picture the owner
    /// asked for once is not asked of its server again at every start ([`PictureCache`]). The
    /// host looks there before it downloads, and what it finds comes through `pictures` like
    /// any download; this is only for saying how much is kept and for forgetting it. Absent
    /// where nothing is kept (the browser, the tests, the sample mailbox).
    pub picture_cache: Option<Box<dyn PictureCache>>,
    /// Set by the window each frame to `true` when the owner turned off keeping downloaded
    /// pictures (`UiState::keep_pictures`, #1346): the host then neither reads nor writes its
    /// picture cache for `pictures` and `sender_images`.
    pub pictures_memory_only: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Desktop: the picture of a sender, by their address, on a background thread, once the
    /// owner turned sender images on ([`sender_images`]): what Gravatar has for the address,
    /// else the icon favicon.im (or else Google) has for its domain, downloaded and kept like
    /// the pictures in mail. The bytes, or why there are none, arrive through the channel.
    /// Once the token can't be upgraded (sender images turned off, the pictures cleared) the
    /// window no longer wants it, and the host asks nothing more for it.
    /// Absent in the browser and the tests: senders keep their initials.
    pub sender_images: Option<Box<dyn Fn(String, std::sync::Weak<()>) -> Receiver<Result<Vec<u8>, String>>>>,
    /// Desktop: RFC 8058's one-click unsubscribe, `POST`ed to the `https:` address a message
    /// gave, on a background thread, as the owner asked (`mailcraft_net::pictures::unsubscribe`:
    /// public hosts only, no redirect, size and time capped). The answer, or why there is none,
    /// arrives through the channel. Absent in the browser and the tests: one click isn't offered.
    pub unsubscribe: Option<Box<dyn Fn(String) -> Receiver<Result<(), String>>>>,
    /// Desktop: look at a subscribed calendar's file on the web (#209), on a background thread,
    /// when the calendar is due: HTTPS only, public hosts only, no cookie, no referrer and no
    /// credentials, size and time capped (`mailcraft_net::subscription::look`). The address is
    /// the owner's and may hold a secret: it is never logged. What came back, or why nothing did,
    /// arrives through the channel and the host wakes the UI. Absent in the browser and the
    /// tests: subscribed calendars are then listed with what they held and not updated.
    pub subscription: Option<Box<dyn Fn(SubscriptionJob) -> Receiver<SubscriptionDone>>>,
    /// Desktop: read an account's calendars from its CalDAV server (#209, `mailcraft_net::dav::look`),
    /// on a background thread, when the owner gave the account one and it is due. The job holds the
    /// account's passwords by origin; the host sends one only in answer to that origin's own
    /// challenge, over TLS, to the pinned certificate when one is set. Absent in the browser and
    /// the tests.
    pub dav: Option<Box<dyn Fn(DavJob) -> Receiver<DavDone>>>,
    /// Desktop: search for an account's calendar and contacts servers (#209, D7,
    /// `mailcraft_net::dav_find`), on a thread of its own, once the owner pressed Find in File ›
    /// Info › Calendars and Contacts. It asks before the password may go to a host that isn't the
    /// owner's ([`dav_find::DavFindEvent::Question`]). Absent in the browser and the tests.
    pub dav_find: Option<Box<dyn Fn(dav_find::DavFindJob) -> Receiver<dav_find::DavFindEvent>>>,
    /// Desktop: remove everything MailCraft keeps on this computer, in the folders the host
    /// itself works in ([`data_removal::DataWipe`], File › Info › Remove MailCraft's data from
    /// this computer, #177). Absent in the browser and the tests.
    pub data_wipe: Option<Box<dyn data_removal::DataWipe>>,
    /// Desktop: make, keep and use the key of an encrypted mailbox ([`mailbox_encryption`], File ›
    /// Info › Encryption), on a background thread. Absent where there is no mailbox file.
    pub mailbox_keys: Option<mailbox_encryption::Host>,
    /// Desktop: the settings folder, and the host's way of showing a folder in the system's file
    /// manager ([`data_removal::DataFolder`], File › Info › Open MailCraft's data folder, #460):
    /// the window shows the open mailbox's own folder instead when it is kept elsewhere. Absent in
    /// the browser, the tests and a run that keeps nothing.
    pub data_folder: Option<data_removal::DataFolder>,
    /// Desktop: ask an account's server when people are free and busy, on a background thread,
    /// for a meeting's Find a Time page ([`scheduling`]). It reads and writes nothing. The
    /// answer, or why there is none, arrives through the channel and the host wakes the UI.
    /// Absent in the browser and for accounts whose server has no calendar: the assistant then
    /// shows the owner's own calendar only, and says so.
    pub free_busy: Option<Box<dyn Fn(FreeBusyRequest) -> Receiver<FreeBusyResult>>>,
    /// Desktop: check an account's calendar connection on a background thread, when the owner
    /// asks for it and at no other time (File › Info › Check Calendar Connection,
    /// [`calendar_sync`]): one appointment is made in the account's main calendar a year ahead,
    /// read back, changed, read back again and deleted, and every step comes back with what the
    /// server answered. Nothing else of the calendar is touched. Absent in the browser.
    pub check_calendar: Option<Box<dyn Fn(CalendarCheckRequest) -> Receiver<CalendarCheckResult>>>,
    /// Desktop: the address an organisation's administrator opens to approve this program, once
    /// for everybody, for everything it asks an owner for (Microsoft's admin-consent page): for
    /// the sign-in settings (with the application id filled in), the directory when it is known
    /// (else empty). It names the application, the directory and the permissions and nothing
    /// else; `None` when there is no such address. Nothing is fetched.
    pub admin_consent_link: Option<Box<dyn Fn(&mailcraft_model::OAuth, &str) -> Option<String>>>,
    /// Desktop: have an administrator approve this program for an organisation, on a background
    /// thread: open that same page of Microsoft's in the system's browser, with a way back to
    /// this machine, and wait for its yes or no ([`approval`]). Only ever on the owner's say-so
    /// ("I'm an administrator"). The answer arrives through the channel and the host wakes the
    /// UI. Absent in the browser.
    pub admin_consent: Option<Box<dyn Fn(AdminConsentRequest) -> Receiver<AdminConsentAnswer>>>,
    /// Desktop: the system's clipboard for what egui's can't carry, HTML: the body of a message
    /// being written copies its selection as HTML and text, and pastes HTML when there is some;
    /// and the text Paste in a text's menu takes (`text_menu`). Absent in the browser and the
    /// tests: copying and pasting are then text, and a text's menu has no Paste to offer.
    pub clipboard: Option<Box<dyn RichClipboard>>,
    /// Desktop, on Linux and the BSDs: under Wayland the window layer's clipboard shortcuts are
    /// off, so Ctrl+X, Ctrl+C and Ctrl+V arrive as key presses and are turned into cut, copy and
    /// paste here ([`paste_keys`]), in the main window and in the windows of their own alike
    /// (#1217); under X11 they stay on, and Shift+Insert, Ctrl+Insert and Shift+Delete are turned
    /// into paste, copy and cut the same way (#2320).
    pub clipboard_keys: bool,
    /// Desktop: what Help › Copy Diagnostics puts on the clipboard (`ui.copyDiagnostics`): the
    /// version, the platform and the end of the logs with addresses, names, paths, hosts, links,
    /// ids and quoted text taken out. Never sent anywhere. Absent in the browser and the tests:
    /// the copy then has the version and the platform only.
    pub diagnostics: Option<Box<dyn Fn() -> String>>,
    /// Desktop, in a build that names the project's report relay (`MAILCRAFT_REPORT_URL`): send
    /// a problem report on a background thread (`mailcraft_net::report::send`), one `POST` of
    /// what the Report a Problem window showed, and nothing else. Run only by the owner's own
    /// click on Send report ([`report_problem`]), never by a command, an agent or by itself. The
    /// reference the relay filed it under, or why it wasn't sent, arrives through the channel
    /// and the host wakes the UI. Absent in the browser, the tests and a fork's build: the window
    /// then offers Open on GitHub alone.
    pub report_send: Option<Box<dyn Fn(mailcraft_model::report::ProblemReport) -> Receiver<Result<u64, mailcraft_model::report::NotSent>>>>,
    /// Desktop: ask, on a background thread, which is the newest release of MailCraft
    /// ([`updates`]): GitHub alone is asked, about this build's repository, and is told nothing of
    /// the owner (`mailcraft_net::update::latest`). The argument says whether a pre-release will
    /// do (the running build is one). The release, or why there is none in words that name no
    /// address, arrives through the channel and the host wakes the UI. Nothing is downloaded or
    /// installed. Absent in the browser and the tests: nothing is asked and nothing is offered.
    pub update_check: Option<Box<dyn Fn(bool) -> Receiver<Result<mailcraft_model::update::Release, String>>>>,
    /// A development build (not one of the project's packages): it never asks about the daily
    /// check for new versions and never checks by itself; Check for Updates still works.
    pub development_build: bool,
    /// Desktop, for a copy that updates itself (the Windows `.msi`, the macOS app, a Linux
    /// AppImage): download, on a background thread, this copy's file of a newer release into
    /// the data folder, and check it by the release's own signature ([`updates`];
    /// `mailcraft_net::update_download`). Where the file is, or why there is none in words that
    /// name no address, arrives through the channel. Nothing is installed. Absent for every
    /// other copy, in the browser and in the tests: the owner is told of new versions, and that
    /// is all.
    pub update_download: Option<Box<dyn Fn(mailcraft_model::update::Release) -> Receiver<Result<std::path::PathBuf, String>>>>,
    /// The organisation has turned updating MailCraft by itself off for every user of the
    /// computer (a policy in the registry on Windows, a file on macOS and Linux): Install
    /// updates automatically is off and can't be turned on, and only the notice remains.
    pub updates_turned_off_by_organisation: bool,
    /// Desktop, for a copy that updates itself: what the host found at this start about the last
    /// update it installed ([`updates::UpdateStart`]): one that wasn't installed after all, or a
    /// newly installed version that didn't start twice running, with the one it replaced kept.
    pub update_start: updates::UpdateStart,
    /// Desktop: the system's notifications, for a reminder falling due and for new mail while the
    /// window isn't in front ([`alerts`]): the host shows what it is handed, says why it can't
    /// when it can't, and hands back which were clicked. Only the window asks for one, never a
    /// command. Absent in the browser and the tests: nothing is shown.
    pub alert: Option<Box<dyn alerts::AlertHost>>,
    /// Desktop: open an address in the system's browser, and say whether one could be started
    /// (the page a sign-in is made on). Absent in the browser and the tests.
    pub open_page: Option<Box<dyn Fn(&str) -> bool>>,
    /// The same as `open_page` for a page a host thread asked for ([`Services::serve_platform`]):
    /// it may wait (for the window to hand the browser its activation token), so it runs on a
    /// thread of its own and never on the window's, whose frame has to keep running meanwhile.
    /// Absent: `open_page` is used, on the window's thread.
    pub open_page_waiting: Option<std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    /// The system's locale (`fr-FR`; the browser's in the browser build), which the interface
    /// language follows while it is Automatic. `None` (the tests, scripts): English.
    pub system_locale: Option<String>,
    /// The system's regional format for dates and times (`en-GB`: `LC_TIME` on Unix, the
    /// browser's language in the browser build), whose region English dates are written for
    /// (#978). `None` (the tests, scripts): the language's own way.
    pub system_time_locale: Option<String>,
    /// Desktop: read, on a background thread, the iCalendar file at an internet calendar's address
    /// (`mailcraft_net::calendar_feed::fetch`: `https://`, or `http://` on a private network only);
    /// the text, or why not in words that name no address, arrives through the channel and the host
    /// wakes the UI ([`feed_sync`]). Absent in the browser and the tests: nothing is read.
    pub feed_fetch: Option<Box<dyn Fn(String) -> Receiver<Result<String, String>>>>,
    /// Web: told the interface language's code (`en`) whenever it changes, for the page's
    /// `<html lang>`.
    pub on_language: Option<Box<dyn Fn(&str)>>,
}

impl Services {
    fn gnome_discovery(&self) -> Option<&gnome_accounts::Discover> {
        self.gnome_accounts
            .as_ref()
            .filter(|_| self.gnome_service_available.as_ref().is_none_or(|probe| probe.load(std::sync::atomic::Ordering::Relaxed)))
    }

    /// Whether this build reaches mail servers at all: with mail connections, over JMAP, or through Exchange Web Services.
    pub fn can_sync(&self) -> bool {
        self.sync.is_some() || self.jmap.is_some() || self.ews.is_some()
    }
}

/// Downloads the picture at a secure web address ([`RichClipboard::picture_downloader`]).
pub type PictureDownloader = std::sync::Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

/// The system's clipboard with HTML on it ([`Services::clipboard`]).
pub trait RichClipboard {
    /// Put `html` on the clipboard with `text` beside it for programs that take text.
    fn put(&self, html: &str, text: &str) -> Result<(), String>;
    /// Put plain text on the clipboard when the source document has no HTML.
    fn put_text(&self, _text: &str) -> Result<(), String> {
        Err("the clipboard cannot write plain text".into())
    }
    /// Put a picture on the clipboard as a picture, as other programs paste one (a drawing
    /// program, a document): `bytes` are a picture file's (PNG, JPEG, GIF or WebP), a
    /// moving one as its first frame.
    fn put_image(&self, _bytes: &[u8]) -> Result<(), String> {
        Err("the clipboard cannot write a picture".into())
    }
    /// The HTML on the clipboard, when what is on it has HTML.
    fn html(&self) -> Option<String>;
    /// The picture on the clipboard as PNG, when what is on it is a picture.
    fn image(&self) -> Option<Vec<u8>> {
        None
    }
    /// Whether the clipboard holds a picture, without reading it where that is cheaper.
    fn has_image(&self) -> bool {
        self.image().is_some()
    }
    /// What downloads the picture at a secure web address, for the GIF the clipboard's HTML names
    /// beside its still frame (`web_gif`): it runs on a thread of its own, with the limits of every
    /// picture from the web, and gives the bytes, or None when it can't. None (the default): this
    /// host downloads nothing, and the still frame stays. The host gives one only where the system's
    /// own emoji panel puts a GIF on the clipboard that way (Windows).
    fn picture_downloader(&self) -> Option<PictureDownloader> {
        None
    }
    /// The text on the clipboard, all of it, for Paste in a text's menu (`text_menu`): a key press
    /// has the system read it, a menu item has nothing to. The menu then does with it what Ctrl+V
    /// does with what the system read.
    fn text(&self) -> Option<String> {
        None
    }
}

pub use reading::images::picture_rgba;

/// The largest side of a picture taken from the clipboard, in pixels.
pub const MAX_PICTURE_SIDE: usize = 4096;

/// A picture from the clipboard, RGBA pixels `width` by `height`, as PNG: what the clipboard's
/// picture is when it is pasted, by a text's menu (`RichClipboard::image`) or by Ctrl+V
/// (`egui::Event::PasteImage`). Nothing when it is no picture of a size that is taken.
pub fn clipboard_picture_png(width: usize, height: usize, rgba: &[u8]) -> Option<Vec<u8>> {
    if width == 0
        || height == 0
        || width > MAX_PICTURE_SIDE
        || height > MAX_PICTURE_SIDE
        || rgba.len() != width.checked_mul(height)?.checked_mul(4)?
    {
        return None;
    }
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(encoder, rgba, u32::try_from(width).ok()?, u32::try_from(height).ok()?, image::ExtendedColorType::Rgba8).ok()?;
    Some(out)
}

/// Files delivered asynchronously ([`Delivered`]).
pub type Inbox = std::sync::Arc<std::sync::Mutex<Vec<Delivered>>>;

/// A file that arrived asynchronously: picked in the browser's picker, or dropped on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivered {
    pub name: String,
    /// Its bytes, or why it has none ([`Unread`]): said, and the other files of its pick go in.
    pub bytes: Result<Vec<u8>, Unread>,
    /// What the picker it was picked in was opened for (`mailbox`, `import`, `attach`, …) and
    /// the message being written that asked, if one did; none for a drop, which goes by its
    /// kind and to the message with the keyboard.
    pub asked: Option<(String, Option<u64>)>,
    /// Which pick it came in, counted by the host: two picks for one message that arrive in the
    /// same frame are two batches, each said by itself. `0` for a drop.
    pub pick: u64,
}

/// Why a file that was picked has no bytes: the host read nothing of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unread {
    /// The browser couldn't read it (the file moved or changed since it was picked); what went
    /// wrong, without the file's name, which the window adds in the reader's language.
    Failed(String),
    /// Larger than a message may carry ([`files::MOST_ATTACHMENT_BYTES`]): never read.
    TooLarge,
    /// Past the most files of one pick ([`files::MOST_ATTACHED`]): never read.
    PastMost,
    /// Past the most bytes of one pick together ([`files::MOST_ATTACHED_BYTES`]): never read,
    /// nor anything picked after it.
    PastTotal,
}

impl Delivered {
    /// A file dropped on the page.
    pub fn dropped(name: String, bytes: Vec<u8>) -> Self {
        Delivered { name, bytes: Ok(bytes), asked: None, pick: 0 }
    }

    /// A file picked in the picker [`Services::open_async`] opened for `purpose`, on behalf of
    /// the message `asking`, read; `pick` numbers the pick it came in.
    pub fn picked(name: String, bytes: Vec<u8>, purpose: &str, asking: Option<u64>, pick: u64) -> Self {
        Delivered { name, bytes: Ok(bytes), asked: Some((purpose.to_string(), asking)), pick }
    }

    /// A file picked as [`Delivered::picked`], of which nothing was read, for `why`.
    pub fn unread(name: String, why: Unread, purpose: &str, asking: Option<u64>, pick: u64) -> Self {
        Delivered { name, bytes: Err(why), asked: Some((purpose.to_string(), asking)), pick }
    }
}

pub use mailcraft_host::{SecretError, SecretStore, StoreState, StoreTrouble};

/// What [`Forgetting::forget`] couldn't show to be gone.
#[derive(Default)]
pub(crate) struct Stayed {
    pub(crate) names: Vec<String>,
    /// Those of them the store still has, or refused with no trouble of its own to tell. (Of the
    /// others nothing says that there is an entry.)
    pub(crate) there: Vec<String>,
}

/// The longest name a secret is kept under, in bytes: it has the account's address, servers and user.
const MAX_SECRET_NAME: usize = 4_096;

/// What became of an entry while the store was being read.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Overtaken {
    /// A newer one was written under its name.
    Written,
    /// It is being deleted: how that ended isn't known yet.
    Asked,
    /// It may still be there: noted, if the read found it.
    Stayed,
    /// Gone, or given up by the owner: it stays so, whatever a later removal can't do.
    Gone,
}

/// Deleting entries from the credential store, whose state is asked once for all of them (#3186).
pub(crate) struct Forgetting<'a> {
    store: &'a dyn SecretStore,
    state: StoreState,
}

impl<'a> Forgetting<'a> {
    /// `first`: one of the names to go. While the whole store is shut it is looked up once, which
    /// lets the owner unlock the store; every further question could be one more dialog.
    pub(crate) fn start(store: &'a dyn SecretStore, first: Option<&String>) -> Self {
        // (Trouble from before says nothing of these.)
        let _ = store.take_trouble();
        let Some(first) = first else { return Self { store, state: StoreState::Open } };
        let mut state = store.state();
        if state == StoreState::Shut {
            let _ = store.get(first);
            let _ = store.take_trouble();
            state = store.state();
        }
        Self { store, state }
    }

    /// The whole store is locked, and was asked to be unlocked.
    pub(crate) fn is_shut(&self) -> bool {
        self.state == StoreState::Shut
    }

    /// Delete each of `keys`: those not shown to be gone, and why the store couldn't be used. The
    /// ones not asked about come first and the ones that failed last, so that a later try begins
    /// with those that didn't stop this one. An entry can fail for its own sake (one another
    /// program made, on macOS), so one is passed over; but each failure may be a prompt
    /// dismissed, so the second is the last.
    pub(crate) fn forget(&self, mut keys: Vec<String>) -> (Stayed, Option<StoreTrouble>) {
        let closed = match self.state {
            StoreState::Shut => Some(StoreTrouble::Locked),
            StoreState::Unreachable => Some(StoreTrouble::Unavailable),
            StoreState::Open | StoreState::PartlyShut => None,
        };
        if closed.is_some() {
            // (Another is looked up first the next time.)
            if !keys.is_empty() {
                keys.rotate_left(1);
            }
            return (Stayed { names: keys, there: Vec::new() }, closed);
        }
        let mut failed = Vec::new();
        let mut done = Vec::new();
        let mut there = Vec::new();
        let mut trouble = None;
        let mut keys = keys.into_iter();
        for key in keys.by_ref() {
            // (Found and deleted is gone. An older copy may still sit in a locked keyring: nothing
            // tells of it, and a name kept for that would never go.)
            let found = self.store.remove_found(&key);
            let mut said = self.store.take_trouble();
            // (Looked for again only without trouble: it may have been a prompt, dismissed.)
            let back = said.is_none().then(|| self.store.read(&key));
            said = said.or_else(|| self.store.take_trouble());
            let gone = found.is_ok() && matches!(back, Some(Ok(None)));
            if matches!(back, Some(Ok(Some(_)))) || (!gone && said.is_none()) {
                there.push(key.clone());
            }
            if !gone || said.is_some() {
                failed.push(key);
            } else {
                done.push((key, found == Ok(true)));
            }
            if said.is_some() && std::mem::replace(&mut trouble, said).is_some() {
                break;
            }
        }
        // (A store that locks itself meanwhile may answer with success and nothing, even between
        // two pieces of one entry: then nothing here is shown to be gone. Not found is gone only in
        // a store that is open as a whole, before and after.)
        if !done.is_empty() {
            let now = self.store.state();
            let steady = now == StoreState::Open || now == self.state;
            let open = now == StoreState::Open && self.state == StoreState::Open;
            failed.extend(done.into_iter().filter(|(_, found)| !(open || (*found && steady))).map(|(key, _)| key));
        }
        (Stayed { names: keys.chain(failed).collect(), there }, trouble)
    }
}

/// Delete each of `keys` from the credential store ([`Forgetting`]): those not shown to be gone.
pub(crate) fn delete_and_check(store: &dyn SecretStore, keys: Vec<String>) -> Vec<String> {
    Forgetting::start(store, keys.first()).forget(keys).0.names
}

/// What the owner is told when the system's credential store couldn't keep or give back a
/// sign-in: in the status bar once, and under the switch in File › Options.
pub fn store_trouble_notice(trouble: StoreTrouble) -> String {
    let why = match trouble {
        StoreTrouble::Unavailable => tl!("The system's credential store didn't answer (on Linux, GNOME Keyring or KWallet provides one)"),
        StoreTrouble::Locked => tl!("The system's credential store is locked, or unlocking it was refused"),
    };
    i18n::fmt(tl!("{why}, so sign-ins aren't remembered: MailCraft asks again each time it starts."), &[("why", why)])
}

/// What giving up the names of entries that stayed means: on its button, and once it is done.
pub(crate) fn names_forgotten() -> &'static str {
    tl!("MailCraft no longer keeps track of these sign-ins. They may still be in the system's credential store, in entries named MailCraft.")
}

/// Whether bytes are an SVG drawing by how they begin, as the reading pane tells one that it
/// draws (#565): for the host, whose picture cache keeps what the reading pane shows.
pub use mailcraft_html::looks_like_svg;

/// The pictures from the web that the host keeps on disk between runs
/// ([`Services::picture_cache`]). The window calls these itself, so they are quick: saying how
/// much is kept reads nothing, and forgetting takes as long as removing the files takes.
pub trait PictureCache {
    /// How many pictures are kept, and how many bytes they take.
    fn usage(&self) -> (usize, u64);
    /// Forget what is kept for one address: what came from there turned out to be no picture,
    /// or the owner wants it asked for afresh.
    fn forget(&self, url: &str);
    /// Forget them all.
    fn clear(&self) -> Result<(), String>;
}

/// What an own identity provider says of itself ([`Services::oauth_discover`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OAuthFound {
    pub authorize: String,
    pub token: String,
    /// Empty when it names none.
    pub revoke: String,
    /// The hosts of those addresses outside the issuer's own domain, for the owner to agree to.
    pub outside: Vec<String>,
    /// It says it hands out no refresh tokens: the owner signs in again each time a token runs out.
    pub no_refresh: bool,
    /// How it takes a client secret (RFC 6749 §2.3.1): in the header unless it lists only the form.
    pub client_auth: mailcraft_model::ClientAuth,
    /// It says its page names itself when it sends the owner back (RFC 9207).
    pub issuer_in_response: bool,
    /// Which of the standard scopes it is asked for: `None` for all of them, else those it lists
    /// ([`mailcraft_model::oauth::base_scopes_for`]).
    pub base_scopes: Option<String>,
}

/// What the host needs to sign an account's owner in ([`Services::sign_in`]). A sign-in on the
/// provider's page that ends without tokens in one of the ways the window has something of its
/// own to say about is answered with exactly [`approval::NEEDS_APPROVAL`],
/// [`approval::SIGN_IN_DECLINED`], [`approval::SIGN_IN_TIMED_OUT`] or [`approval::NO_BROWSER`]
/// as its error; any other error is shown as it is.
pub struct SignInRequest {
    /// The account, or 0 while one is being set up.
    pub account: Id,
    /// The account's sign-in settings; an empty client id means the host's own.
    pub oauth: mailcraft_model::OAuth,
    /// The address, offered to the provider's page so the owner needn't type it.
    pub email: String,
    /// A refresh token from earlier in this session to try first; empty when there is none.
    pub refresh: String,
    /// Set by the host when the provider turned `refresh` down, whatever the page it then puts up
    /// comes to: the account has to be signed in again (#1556).
    pub refresh_refused: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The client secret for this one sign-in: Google Desktop registration's installed-app
    /// secret, or the one registered at an own identity provider (from the system's credential
    /// store, or typed this session); empty for none. Sent to the provider's token address alone;
    /// never stored in a mailbox or passed to an IMAP/SMTP server.
    pub client_secret: String,
    /// Set when the owner gives up waiting, for the host to stop too.
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Nobody asked for this (a Send/Receive that started by itself): renew with the refresh
    /// token or give up, but don't put a sign-in page in front of the owner.
    pub quiet: bool,
    /// Ask for what Microsoft Graph needs (sending, calendar, contacts) rather than for mail:
    /// the owner chose "Connect calendar and contacts".
    pub graph: bool,
    /// Ask for mail alone, without the calendar and contacts along: the owner's way out when the
    /// provider's page won't have the fuller request.
    pub mail_only: bool,
    /// With `graph`: ask also for what reading the Favorites of Outlook takes (the owner chose
    /// "Show Outlook's Favorites"). The tokens that come back are then good for that too. A no
    /// that is not the owner's to change is answered with exactly
    /// [`favorites_sync::NEEDS_APPROVAL`], [`favorites_sync::REFUSED_BY_ORGANISATION`] or
    /// [`favorites_sync::REFUSED_FOR_ACCOUNT`].
    pub favorites: bool,
    /// With `graph`: ask also for reading and changing mail (`Mail.ReadWrite`), for an account kept
    /// in step through Microsoft Graph (R3).
    pub mail_write: bool,
<<<<<<< HEAD
    /// With `graph`: ask for reading the shared mailboxes the owner was given Full Access to
    /// (`Mail.ReadWrite.Shared`, #70) as well, by itself: the owner opened one and it is to be
    /// read. Never with a sign-in of any other kind. A no that is not the owner's to change is
    /// answered as for the Favorites ([`favorites_sync::NEEDS_APPROVAL`]…).
    pub shared: bool,
    /// With `shared`: ask for sending from shared mailboxes (`Mail.Send.Shared`, #70) as well,
    /// by itself: the owner is sending from one for the first time, and said go ahead. Never
    /// with a sign-in of any other kind.
    pub shared_send: bool,
    /// Ask for reading other people's calendars (`Calendars.ReadWrite.Shared`, #70) as well, by
    /// itself, never with a sign-in of any other kind: with `shared`, the owner ticked a shared
    /// mailbox's calendar and said go ahead; with `graph` alone, the owner opened a calendar by
    /// address and it is to be read (Open Shared Calendar). One permission, one question.
    pub shared_calendars: bool,
    /// With `graph`: ask for reading and changing the owner's To Do lists and tasks
    /// (`Tasks.ReadWrite`, #248) by itself, never with a sign-in of any other kind: a job found
    /// the sign-in doesn't cover it, and the owner said go ahead.
    pub tasks: bool,
    /// With `graph`: ask for changing the rules the account's server keeps
    /// (`MailboxSettings.ReadWrite`, #566) by itself, never with a sign-in of any other kind: a
    /// rule is to go to the server, the sign-in doesn't cover it, and the owner said go ahead.
    pub rules: bool,
    /// With `graph`: ask for changing the mailbox's settings (`MailboxSettings.ReadWrite`), for
    /// its automatic replies, by itself, never with a sign-in of any other kind: a change found
    /// the sign-in doesn't cover it, and the owner said go ahead.
    pub replies: bool,
    /// Proddyt Labs fork: ask Google's page for the owner's Google Tasks alone
    /// (`https://www.googleapis.com/auth/tasks`), by itself, never with a mail sign-in: the owner
    /// chose Connect Google Tasks. The refresh token that comes back is for the tasks and nothing
    /// else, and is kept apart from mail's.
    pub google_tasks: bool,
=======
    /// With `graph`: the one page for an account that signed in before a sign-in's page asked for
    /// everything (`mailcraft_net::oauth::sign_in_for_sync`): what keeping the owner's to-dos,
    /// rules, automatic replies and categories in step with the server takes (`Tasks.ReadWrite`,
    /// `MailboxSettings.ReadWrite`, #661) and, for an account that isn't a personal one, what
    /// reading and sending from shared mailboxes and reading the calendars shared with him take
    /// (`Mail.ReadWrite.Shared`, `Mail.Send.Shared`, `Calendars.ReadWrite.Shared`, #70). Something
    /// found the sign-in doesn't cover it, and the owner said go ahead (or asked for a shared
    /// mailbox to be read). A no that is not the owner's to change is answered as for the Favorites
    /// ([`favorites_sync::NEEDS_APPROVAL`]…).
    pub sync: bool,
>>>>>>> upstream/main
}

pub use mailcraft_host::calendar::{CalendarCheckRequest, CalendarCheckResult, CalendarCheckStep};
pub use mailcraft_host::graph::{GraphRequest, GraphResult};

/// A sign-in the host is busy with.
struct SigningIn {
    /// For Microsoft Graph (calendar, contacts, sending) rather than for mail.
    graph: bool,
    /// And for the Favorites of Outlook with it ([`favorites_sync`]).
    favorites: bool,
    /// Nobody asked for it (a Send/Receive that started by itself).
    quiet: bool,
    account: Id,
    /// The saved account at the start of the request. Its credential identity must still match
    /// when the answer arrives; unrelated account preferences may have changed meanwhile.
    snapshot: Option<mailcraft_model::Account>,
    /// With `sync`: the shared mailbox that is read once it is had (#70: the owner asked for it to
    /// be read, or is adding it).
    shared: Option<Id>,
<<<<<<< HEAD
    /// And for sending from it: what waits in its Outbox goes once it is had, or is held.
    shared_send: bool,
    /// And for reading other people's calendars (one permission): a shared mailbox's (with
    /// `shared`) or those opened by address (without); read once it is had (#70).
    shared_calendars: bool,
    /// And for the To Do lists (#248).
    tasks: bool,
    /// And for changing the rules on the server (#566).
    rules: bool,
    /// And for changing the automatic replies.
    replies: bool,
    /// Proddyt Labs fork: for the owner's Google Tasks alone.
    google_tasks: bool,
=======
    /// The one page for an older sign-in ([`server_sync`]).
    sync: bool,
>>>>>>> upstream/main
    /// The owner signs in on a page in the browser (no kept token to renew it with).
    browser: bool,
    /// The mailbox opening it was started under ([`Session::openings`]): an answer that comes
    /// after another mailbox took its place is thrown away.
    opening: u64,
    /// The application it went through (the effective client id; not a secret).
    client: String,
    rx: Receiver<Result<Tokens, String>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The provider turned down the refresh token it went with ([`SignInRequest::refresh_refused`]).
    refresh_refused: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// A switch's new state from a command's params: `value` when it is given (true or false), or
/// else `now` turned over.
fn switched(p: &serde_json::Value, now: bool) -> Result<bool, String> {
    match p.get("value") {
        None => Ok(!now),
        Some(v) => v.as_bool().ok_or_else(|| "`value` is true or false".to_string()),
    }
}

/// A `ui.*` switch: set to `p`'s `value`, or turned over when none is given; the answer says where
/// it is. A `value` that isn't true or false is refused, and the switch stays as it was.
fn flip(switch: &mut bool, p: &serde_json::Value) -> Result<Value, String> {
    *switch = switched(p, *switch)?;
    Ok(json!({"value": *switch}))
}

/// UI state that persists between runs (and that agents can read and set).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiState {
    pub tab: String,
    pub backstage: bool,
    pub backstage_page: String,
    pub ribbon_collapsed: bool,
    /// The ribbon's layout: one row of commands (simplified, the default), or three rows in groups.
    pub ribbon_mode: ribbon::Mode,
    /// Format Text › Show/Hide ¶ (#1278): paragraph marks, spaces, tabs and manual line breaks
    /// while a message or a signature is edited. Off until the owner turns it on, and kept with
    /// the other window settings. The marks are painted over the text; they are not part of the
    /// message and are not sent.
    pub show_formatting_marks: bool,
    /// Interface theme: light, Classic Light (#1203), dark, or follow the OS appearance.
    pub theme: theme::Appearance,
    /// High contrast: a stronger version of whichever theme is in use.
    #[serde(deserialize_with = "theme::lenient_bool")]
    pub high_contrast: bool,
    /// File › Options › General › Animations (#1183): as the system says, on or off.
    pub animations: motion::Motion,
    /// Desktop: the close button hides the window while mail and reminders keep running.
    #[serde(deserialize_with = "theme::lenient_bool")]
    pub close_to_tray: bool,
    /// The owner has seen where the window goes on its first close to the tray (#544).
    #[serde(deserialize_with = "theme::lenient_bool")]
    pub close_to_tray_notice_seen: bool,
    /// Where the mailbox was kept at an end of MailCraft, when its own place was another's by then
    /// ([`kept_unsaved`]), the last one at the end: said at every start until the line is put away.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept_unsaved: Vec<kept_unsaved::KeptUnsaved>,
    /// The accent colour of the window.
    pub accent: theme::Accent,
    /// The colour of the custom accent (`accent` = `custom`), as "#rrggbb"; anything else reads
    /// as none and the default custom colour is used.
    #[serde(default, with = "theme::color_option")]
    pub custom_accent: Option<egui::Color32>,
    /// The greys of the dark theme: neutral (the default) or tinted blue (#1384).
    pub dark_style: theme::DarkStyle,
    /// What the window shows when MailCraft starts: Mail (the default), or the module that was
    /// open when it was closed (#1400).
    pub start_view: start_view::StartView,
    /// A message's body on a light page in the light theme's colours, as its sender made it, also
    /// when the window is dark: the reading pane and a message's own window, not its header.
    pub light_messages: bool,
    /// The message being written on a light page in the light theme's colours, also when the
    /// window is dark (#2172): its text, its signature and the original under it, and a signature
    /// in File › Signatures. Only the screen: what is sent is as it was written.
    pub light_compose: bool,
    /// Check spelling while a message is written. On unless the owner turns it off.
    #[serde(deserialize_with = "spelling::read_on")]
    pub check_spelling_as_you_type: bool,
    /// Default spelling language: empty is Automatic. A tag the host no longer offers is ignored.
    /// Off is a choice for one message, not a saved default.
    #[serde(deserialize_with = "spelling::read_language")]
    pub spelling_language: String,
    /// Words the owner added, kept between runs. Cleaned and capped when read.
    #[serde(deserialize_with = "spelling::read_dictionary")]
    pub custom_dictionary: Vec<String>,
    /// Skip a word whose letters are all capitals.
    #[serde(deserialize_with = "spelling::read_on")]
    pub spelling_ignore_uppercase: bool,
    /// Skip a word that contains a digit.
    #[serde(deserialize_with = "spelling::read_on")]
    pub spelling_ignore_numbers: bool,
    /// File › Options › Mail, "Open new messages, replies and forwards in a new window" (#286):
    /// New Email, a reply or a forward the owner starts opens in a window of its own rather than
    /// in the reading pane. Off unless the owner turns it on; kept as `repliesInWindow`.
    pub replies_in_window: bool,
    /// Options › Show Fields › Bcc: the Bcc line is shown in the messages being written (a message that has Bcc
    /// recipients shows it anyway). Off until the owner turns it on.
    pub show_bcc: bool,
    /// Options › Show Fields › Cc: the same for the Cc line (a message that has Cc recipients shows it anyway).
    pub show_cc: bool,
    /// A picture that comes as an attachment is shown as a small picture rather than as a chip
    /// with its name (#834), in every message; the choice is a checkbox in File › Options.
    /// On unless the owner turns it off (classic Outlook shows chips; the issue asks for
    /// pictures); kept as `attachmentPictures`.
    pub attachment_pictures: bool,
    /// File › Options › Mail: the known tracking codes come off a link from somebody else when
    /// the owner opens it or copies its address. On unless the owner turns it off.
    pub remove_tracking_codes: bool,
    /// Actions for horizontal gestures on a message row.
    pub swipe_left: swipe::Action,
    pub swipe_right: swipe::Action,
    /// Interface size in percent: scales the whole interface on top of the system's display scale.
    pub interface_size: theme::InterfaceSize,
    /// Desktop main window geometry. Saved preferences use egui points at `interface_size`.
    /// While the app is running, `MailApp::ui` keeps this in native logical points.
    pub window: Option<window_geometry::WindowGeometry>,
    /// Desktop: the size and place each kind of window of its own last had (#286), for the next
    /// one of its kind.
    pub window_places: window_places::Places,
    /// Interface language: `auto` or a language code.
    pub language: String,
    /// Engine preferences; the session owns them while running (see [`MailApp::prefs`]). Settings
    /// saved without them (an older install's) are read back on the engine's own, not on a new
    /// install's: an owner who never chose is not moved onto what a new install turns on (#755).
    #[serde(default = "mailcraft_engine::Prefs::default")]
    pub options: mailcraft_engine::Prefs,
    /// How the window was arranged; the session owns it while running.
    pub view: mailcraft_engine::ViewState,
    /// The address of the account whose tasks the list showed (`view.task_account`): an account's
    /// id is that account in its own mailbox only (#632).
    pub task_account_address: String,
    /// The address of the account whose contacts People showed (`view.people_account`), for the
    /// same reason (#631).
    pub people_account_address: String,
    /// Trusted local paths, scoped to the mailbox and named signature, never imported with mail.
    pub signature_files: std::collections::HashMap<String, signature_files::Setting>,
    pub folder_pane_width: f32,
    pub list_width: f32,
    /// The message list's height with the reading pane at the bottom, as the owner dragged it
    /// (#1372; 0: a share of the window's height).
    pub list_height: f32,
    /// Send/Receive Progress's width, and the height of its list of accounts (0: as tall as what
    /// it lists, up to a limit), as the owner dragged them (#145).
    pub sync_panel_width: f32,
    pub sync_panel_height: f32,
    /// The Rules dialog's size, as the owner dragged its edges (#566); 0 for its own.
    pub rules_width: f32,
    pub rules_height: f32,
    /// Folders shown collapsed in the folder pane.
    pub collapsed_folders: Vec<Id>,
    /// The pin on the Favorites heading: on, All Accounts and the Favorites stay in view at the top
    /// of the folder pane while the folders under them scroll; off, all scroll together. Kept as
    /// `pinFavorites`.
    pub pin_favorites: bool,
    /// The folder pane lists All Accounts (#625) at its top, with two mailboxes at least. On unless
    /// the owner turns it off in View › Layout; kept as `showAllAccounts`.
    pub show_all_accounts: bool,
    /// Mailbox files opened lately, most recent first.
    pub recent: Vec<String>,
    /// The application (client) id Microsoft knows this installation by, for accounts that sign
    /// in on Microsoft's page and name none of their own. An identifier, not a secret.
    pub microsoft_client_id: String,
    /// Override MailCraft's Google Desktop client ID from File > Options; empty uses build's.
    pub google_client_id: String,
    /// Keep passwords and sign-ins in the operating system's credential store between runs.
    pub remember_sign_in: bool,
    /// Passwords and sign-ins kept by the system are filed under the servers they go to; the
    /// ones kept before that were moved (once, for the mailbox opened at start).
    pub sign_ins_bound: bool,
    /// The names 0.19 kept an IMAP account's password and sign-in under, without the user, whose
    /// entries are nobody's any more ([`MailApp::end_old_names`]): a hash of each.
    pub old_names_ended: Vec<String>,
    /// The names (never the secrets) of every entry MailCraft has put in the credential store,
    /// so that removing the data, or turning remembering off, finds the ones of mailboxes that
    /// are no longer open.
    pub remembered_keys: Vec<String>,
    /// Mailbox files whose accounts' servers the owner confirmed, with a fingerprint of the
    /// addresses and servers confirmed ([`unconfirmed`]).
    pub confirmed_mailboxes: Vec<ConfirmedMailbox>,
    /// The messages seen held in an Outbox, each as its id and date: a desktop alert tells of a
    /// held message once, also across restarts ([`alerts`]).
    pub held_told: Vec<(u64, i64)>,
    /// Reminders the owner dismissed ([`reminders`]), so they don't come back at the next start.
    pub dismissed_reminders: Vec<String>,
    /// Download the pictures mail refers to on the web without being asked. Off unless the owner
    /// turns it on: a picture on the web tells its sender that the message was opened.
    pub download_pictures: bool,
    /// Download the pictures of mail from an address in the contacts without being asked, when
    /// the server vouches for the sender (#891). Off unless the owner turns it on.
    pub download_pictures_from_contacts: bool,
    /// Senders whose pictures are downloaded without asking (addresses, in lower case).
    pub picture_senders: Vec<String>,
    /// The part of the settings that names people and places, encrypted, in a settings file
    /// ([`private_settings`]): empty while the window has opened it, and where there is no key for it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sealed: String,
    /// Sealed parts of before whose key this computer's credential store hasn't got, kept as they
    /// are for when it has it again ([`private_settings`]); the latest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sealed_aside: Vec<String>,
    /// The credential store was asked for the key of these settings, and its owner left it locked:
    /// it isn't asked again while it is, unless something is sealed by that key
    /// ([`private_settings`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub settings_key_declined: bool,
    /// Remembering was turned off while these sealed parts of the settings (the beginning of each),
    /// which name entries of the credential store, couldn't be read: the entries they name go once
    /// they can, even if remembering is on again by then ([`private_settings`]). No other part's do.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forget_sign_ins_in: Vec<String>,
    /// Domains whose senders' pictures are downloaded without asking (`shop.example`: what
    /// follows the `@` of an address, in lower case, and that domain only).
    pub picture_domains: Vec<String>,
    /// Show the pictures of the senders the owner knows, or whose mail's pictures are downloaded,
    /// in the message list, from Gravatar, favicon.im and Google. Off unless the owner turns it on:
    /// asking tells those services whose pictures are looked at.
    pub sender_images: bool,
    /// Keep the pictures downloaded from the web on this computer's disk (#1346). On unless the
    /// owner turns it off: then they live in memory only, are fetched again when next needed.
    pub keep_pictures: bool,
    pub attachment_previews: bool,
    /// Attachment formats the owner chose to preview without a separate confirmation.
    #[serde(deserialize_with = "read_attachment_preview_without_warning", skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub attachment_preview_without_warning: std::collections::BTreeSet<attachment_preview::Format>,
    /// The groups of the calendar list that are folded away under their headings.
    pub collapsed_calendar_groups: Vec<String>,
    /// Whether MailCraft looks for new versions once a day ([`updates`]): off until the owner says.
    pub update_check: updates::UpdateCheck,
    /// How many starts the owner was asked about it at, without an answer.
    pub update_asked: u8,
    /// When a check for a new version last got an answer (seconds since 1970; 0: never).
    pub update_checked: i64,
    /// The last newer version the owner was told of (`0.4.3`), so it is said once.
    pub update_told: String,
    /// Whether a copy that updates itself downloads a new version by itself, while the daily
    /// check is on ([`updates`]): on unless the owner turns it off.
    pub update_install: bool,
    /// A version that isn't installed by itself: the one the owner went back from because it
    /// didn't start ([`updates`]). Newer ones are.
    pub update_skip: String,
    /// The owner has been told, once, that MailCraft now installs its updates itself.
    pub update_install_told: bool,
    /// The owner has been told, once, that the window is drawn without the graphics card
    /// ([`software`]).
    pub software_told: bool,
    /// Show a desktop alert when new mail arrives in an Inbox of the owner's own accounts while
    /// the window isn't in front ([`alerts`]): on unless the owner turns it off.
    pub alert_new_mail: bool,
    /// Show a desktop alert for each reminder as it falls due: on unless the owner turns it off.
    pub alert_reminders: bool,
    /// Leave subjects, senders, titles, places and account names out of desktop alerts and window
    /// titles, which the system shows to whoever sees the screen (a lock screen, a task switcher, a
    /// shared window) and hands to other programs: off unless the owner turns it on.
    pub private_titles: bool,
    /// macOS: the number of unread messages in the Inboxes of the owner's own server accounts on
    /// MailCraft's icon in the Dock (#2859), the mail the tray's dot stands for: on unless the
    /// owner turns it off.
    #[serde(deserialize_with = "theme::lenient_bool_on")]
    pub dock_badge: bool,
    /// The filters Advanced Search's Add filters puts in its panel (#329).
    pub advanced_filters: advanced_search::Filters,
    /// The public facts of the private keys imported in File › Options › Security (#30): never
    /// a key or a passphrase, which the system's credential store holds ([`own_keys`]).
    pub imported_keys: Vec<own_keys::ImportedKey>,
}

/// A format from a newer version must not discard the rest of the owner's settings.
fn read_attachment_preview_without_warning<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<std::collections::BTreeSet<attachment_preview::Format>, D::Error> {
    let saved = Value::deserialize(deserializer)?;
    Ok(saved.as_array().into_iter().flatten().filter_map(|value| serde_json::from_value(value.clone()).ok()).collect())
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            tab: "Home".into(),
            backstage: false,
            backstage_page: "info".into(),
            ribbon_collapsed: false,
            ribbon_mode: ribbon::Mode::default(),
            show_formatting_marks: false,
            theme: theme::Appearance::default(),
            high_contrast: false,
            animations: motion::Motion::default(),
            close_to_tray: false,
            close_to_tray_notice_seen: false,
            kept_unsaved: Vec::new(),
            accent: theme::Accent::default(),
            custom_accent: None,
            dark_style: theme::DarkStyle::default(),
            start_view: start_view::StartView::default(),
            light_messages: false,
            light_compose: false,
            check_spelling_as_you_type: true,
            spelling_language: String::new(),
            custom_dictionary: Vec::new(),
            spelling_ignore_uppercase: true,
            spelling_ignore_numbers: true,
            replies_in_window: false,
            show_bcc: false,
            show_cc: false,
            attachment_pictures: true,
            remove_tracking_codes: true,
            swipe_left: swipe::Action::None,
            swipe_right: swipe::Action::None,
            interface_size: theme::InterfaceSize::default(),
            window: None,
            window_places: Default::default(),
            language: i18n::AUTO.into(),
            options: fresh_options(),
            view: mailcraft_engine::ViewState::default(),
            task_account_address: String::new(),
            people_account_address: String::new(),
            signature_files: Default::default(),
            folder_pane_width: 230.0,
            list_width: 380.0,
            list_height: 0.0,
            sync_panel_width: sync_panel::WIDTH,
            sync_panel_height: 0.0,
            rules_width: 0.0,
            rules_height: 0.0,
            collapsed_folders: Vec::new(),
            pin_favorites: false,
            show_all_accounts: true,
            recent: Vec::new(),
            microsoft_client_id: String::new(),
            google_client_id: String::new(),
            remember_sign_in: true,
            sign_ins_bound: false,
            old_names_ended: Vec::new(),
            remembered_keys: Vec::new(),
            confirmed_mailboxes: Vec::new(),
            held_told: Vec::new(),
            dismissed_reminders: Vec::new(),
            advanced_filters: Default::default(),
            download_pictures: false,
            download_pictures_from_contacts: false,
            sealed: String::new(),
            sealed_aside: Vec::new(),
            settings_key_declined: false,
            forget_sign_ins_in: Vec::new(),
            picture_senders: Vec::new(),
            picture_domains: Vec::new(),
            sender_images: false,
            keep_pictures: true,
            attachment_previews: false,
            attachment_preview_without_warning: Default::default(),
            collapsed_calendar_groups: Vec::new(),
            update_check: updates::UpdateCheck::default(),
            update_asked: 0,
            update_checked: 0,
            update_told: String::new(),
            update_install: true,
            update_skip: String::new(),
            update_install_told: false,
            software_told: false,
            alert_new_mail: true,
            alert_reminders: true,
            private_titles: false,
            dock_badge: true,
            imported_keys: Vec::new(),
        }
    }
}

impl UiState {
    /// The colour a custom accent shows: the one saved, or the default when none was picked yet.
    pub fn custom_accent_color(&self) -> egui::Color32 {
        self.custom_accent.unwrap_or(theme::DEFAULT_CUSTOM_COLOR)
    }

    /// The main window from saved preferences, in the native logical points used at launch.
    pub fn restored_window(&self) -> Option<window_geometry::WindowGeometry> {
        self.window?.scaled(self.interface_size.zoom_factor()).sanitized()
    }
}

/// The engine's preferences in the window's settings for a new install: the engine's own, but
/// for what the window turns on that a session without its settings (`mailcraft-cli run`,
/// headless `mcp`) leaves off. An answered meeting request goes from the Inbox to Deleted Items,
/// as in Outlook (#755); a saved choice, on or off, is read back as it was.
fn fresh_options() -> mailcraft_engine::Prefs {
    mailcraft_engine::Prefs { delete_answered_requests: true, ..Default::default() }
}

/// Most screenshots waiting for their picture at once; one more is refused.
const MAX_SHOTS: usize = 16;

/// How long a save runs before the status bar says how far it has got ([`MailApp::saving_text`]).
const SAVING_SHOWN_AFTER_MS: u64 = 700;

/// How long one frame goes on taking in the pieces of a Send/Receive that are waiting
/// ([`MailApp::poll_sync`]): once at least, then again while this lasts.
const SYNC_FRAME_BUDGET: std::time::Duration = std::time::Duration::from_millis(8);
/// Most new messages in the pieces taken in together: a batch stops growing once it has these.
const SYNC_BATCH_MESSAGES: usize = 500;

/// What `ui.pinFavorites` takes and answers.
const PIN_FAVORITES_PARAMS: &str = r#"{"value"?: bool (default: toggle)} — whether All Accounts and the Favorites stay in view at the top of the folder pane while the folders under them scroll (off unless turned on; the pin on the Favorites heading, or on the All Accounts heading without Favorites). Answers the switch"#;

/// What `ui.showAllAccounts` takes and answers.
const SHOW_ALL_ACCOUNTS_PARAMS: &str = r#"{"value"?: bool (default: toggle)} — whether the folder pane lists All Accounts (every account's Inbox, Drafts… in one list) at its top, with two mailboxes at least; on unless turned off. A row of it put among the Favorites stays there and opens. Turned off while a list of All Accounts that is no favourite is in view, the list goes back to that folder of the default account"#;

/// UI-level commands (`ui.*`): id, label, location, params. They change the window, not the
/// mailbox, and are listed with the engine's commands in command search and `engine.commands`.
pub const UI_COMMANDS: &[(&str, &str, &str, &str)] = &[
    (
        "ui.signatureFile",
        "Signature from File",
        "File › Signatures",
        r#"{"name": string (signature; or "account": number for its default), "enabled"?: bool, "path"?: string} — desktop owner only; keeps the saved signature as fallback"#,
    ),
    (
        "ui.chooseSignatureFile",
        "Choose Signature File",
        "File › Signatures",
        r#"{"name": string (signature; or "account": number for its default)} — desktop owner only; opens the system file picker"#,
    ),
    ("ui.tab", "Show Ribbon Tab", "Ribbon", r#"{"tab": "Home"|"Send / Receive"|"Folder"|"View"|"Help"}"#),
    ("ui.backstage", "File", "Ribbon", r#"{"value"?: bool, "page"?: "info"|"open"|"options"|"about"}"#),
    ("ui.collapseRibbon", "Collapse the Ribbon", "Ribbon", r#"{"value"?: bool}"#),
    ("ui.ribbonMode", "Ribbon Layout", "View › Layout", r#"{"value": "simplified"|"classic"}"#),
    (
        "ui.showFormattingMarks",
        "Show/Hide formatting marks",
        "Format Text › Paragraph",
        r#"{"value"?: bool} — on draws paragraph marks, spaces, tabs and manual line breaks while a message or a signature is edited; off hides them. They are not part of the message"#,
    ),
    (
        "ui.dialog",
        "Open Dialog",
        "Window",
<<<<<<< HEAD
        r#"{"name": "commands"|"event"|"meeting"|"editEvent"|"contact"|"editContact"|"task"|"editTask"|"folder"|"goToDate"|"moveItems"|"copyItems"|"openCalendar"|"subscribeCalendar"|"link"|"dateTime"|"wordCount"|"account"|"categories"|"rules"|"junkOptions"|"about"|"contributors"|"testers"|"reportProblem"|"proposeTime"|"forwardMeeting"|"proposals", …} (account: "email"?: string to start with, or "id": number for that account's settings, and with "page": "approval" the page that says what to do when its organisation has to approve MailCraft first (as `ui.approvalHelp` opens it); proposeTime: "id"?: number (an item of the calendar) | "message": number (an invitation in the mail); forwardMeeting: "id"?: number; proposals: "id"?: number | "message": number; moveItems, copyItems: the folder for the selected messages (Move to Folder and Copy to Folder without one), never other messages; junkOptions: "list"?: "safe"|"blocked" (the page it opens on); categories: "account"?: number (whose list it opens on); rules: "folder"?: number, "id"?: number (the New rule filled in to move the mail of that message's sender, default the selected one's, to the folder: Always Move Messages From This Sender) — the first two write to other people only from their own Propose and Send buttons)"#,
=======
        r#"{"name": "commands"|"event"|"meeting"|"editEvent"|"contact"|"editContact"|"task"|"editTask"|"folder"|"goToDate"|"moveItems"|"copyItems"|"openCalendar"|"subscribe"|"link"|"dateTime"|"wordCount"|"account"|"gnomeAccounts"|"categories"|"rules"|"junkOptions"|"about"|"contributors"|"testers"|"reportProblem"|"proposeTime"|"forwardMeeting"|"proposals", …} (account: "email"?: string to start with, or "id": number for that account's settings, and with "page": "approval" the page that says what to do when its organisation has to approve MailCraft first (as `ui.approvalHelp` opens it); proposeTime: "id"?: number (an item of the calendar) | "message": number (an invitation in the mail); forwardMeeting: "id"?: number; proposals: "id"?: number | "message": number; moveItems, copyItems: the folder for the selected messages (Move to Folder and Copy to Folder without one), never other messages; junkOptions: "list"?: "safe"|"blocked" (the page it opens on); categories: "account"?: number (whose list it opens on); rules: "folder"?: number, "id"?: number (the New rule filled in to move the mail of that message's sender, default the selected one's, to the folder: Always Move Messages From This Sender), or "message": number (Create Rule…: the New rule offering that message's sender, subject and the address it was sent to as conditions to tick, none ticked) — the first two write to other people only from their own Propose and Send buttons)"#,
>>>>>>> upstream/main
    ),
    ("ui.closeDialog", "Close Dialog", "Window", "{}"),
    (
        "ui.spelling",
        "Spelling Options",
        "File › Options",
        r#"{"asYouType"?: bool, "language"?: string ("" = Automatic, else a tag the host offers; "off" is not a saved choice), "ignoreUppercase"?: bool, "ignoreNumbers"?: bool} — with no params, answers {"asYouType", "language", "ignoreUppercase", "ignoreNumbers", "customWords": number}"#,
    ),
    (
        "ui.dictionary.add",
        "Add to Dictionary",
        "File › Options",
        r#"{"word": string} — letters, digits, apostrophes and hyphens, 1 to 64 characters. A duplicate (a lowercase entry matches any casing) is a success that adds nothing. A full dictionary (10000 words) is an error. Answers {"word", "added": bool}"#,
    ),
    (
        "ui.dictionary.remove",
        "Remove from Dictionary",
        "File › Options",
        r#"{"word": string} — removes every entry that names the word, exactly or without regard to case. Absent is an error. Answers {"word", "removed": number}"#,
    ),
    (
        "ui.dictionary.ignore",
        "Ignore All",
        "Message",
        r#"{"word": string} — ignore the word until MailCraft quits (not saved). A duplicate is a success. A full list (10000 words) is an error. Answers {"word", "ignored": true}"#,
    ),
    ("ui.dictionary.list", "List Dictionary", "File › Options", r#"{} — the custom dictionary, the owner's words. Answers {"words": [string]}"#),
    ("ui.theme", "Interface Theme", "File › Options", r#"{"value": "light"|"classicLight"|"dark"|"system"}"#),
    ("ui.highContrast", "High Contrast", "File › Options", r#"{"on": true|false}"#),
    (
        "ui.animations",
        "Animations",
        "File › Options",
        r#"{"value": "system"|"on"|"off"} — whether the window's animations play: as the system says (Windows' Animation effects; where the system says nothing, they play), always, or never (menus and sections open at once, scrolling to a place jumps there; a spinner still turns)"#,
    ),
    (
        "ui.accent",
        "Accent Colour",
        "File › Options",
        r##"{"accent": "blue"|"teal"|"violet"|"graphite"|"custom"|"#rrggbb", "color"?: "#rrggbb"|[r, g, b]} — with "custom", "color" picks the colour of your own (without it, the one last picked is kept); "#rrggbb" as "accent" itself picks a custom colour straight away"##,
    ),
    ("ui.darkStyle", "Dark Theme Style", "File › Options", r#"{"value": "neutral"|"blue"}"#),
    (
        "ui.startView",
        "Start In",
        "File › Options",
        r#"{"value": "mail"|"last"} — what the window shows when MailCraft starts: Mail, or the module that was open when it was closed (Mail, Calendar, People or Tasks)"#,
    ),
    (
        "ui.lightMessages",
        "Messages on a Light Background",
        "File › Options",
        r#"{"value"?: bool (default: toggle)} — a message's body on a light page as its sender made it, also in the dark theme"#,
    ),
    (
        "ui.lightCompose",
        "Write on a Light Background",
        "File › Options",
        r#"{"value"?: bool (default: toggle)} — the message being written (and a signature in File › Signatures) on a light page, also in the dark theme; what is sent is unchanged"#,
    ),
    (
        "ui.showBcc",
        "Show Bcc",
        "Message",
        r#"{"value"?: bool (default: toggle)} — whether a new message opens with its Bcc line shown (off unless turned on; a message with Bcc recipients shows it anyway)"#,
    ),
    (
        "ui.showCc",
        "Show Cc",
        "Message",
        r#"{"value"?: bool (default: toggle)} — whether a new message opens with its Cc line shown (off unless turned on; a message with Cc recipients shows it anyway)"#,
    ),
    ("ui.pinFavorites", "Pin All Accounts and Favorites to the Top", "Folder Pane", PIN_FAVORITES_PARAMS),
    ("ui.showAllAccounts", "All Accounts in the Folder Pane", "View › Layout", SHOW_ALL_ACCOUNTS_PARAMS),
    (
        "ui.repliesInWindow",
        "Open Replies and Forwards in a New Window",
        "File › Options",
        r#"{"value"?: bool (default: toggle)} — whether a reply or a forward started in the main window opens in a window of its own rather than in the reading pane (off unless turned on; from a message's own window they always do). Answers the switch"#,
    ),
    ("ui.swipeAction", "Swipe Action", "File › Options", r#"{"direction": "left"|"right", "action": "none"|"delete"|"archive"|"read"|"flag"}"#),
    (
        "ui.attachmentPictures",
        "Show Picture Attachments as Pictures",
        "Message",
        r#"{"value"?: bool (default: toggle)} — whether a PNG, JPEG, GIF or WebP that comes as an attachment is shown as a small picture rather than as a chip with its name, in every message (on unless turned off). Answers the switch"#,
    ),
    (
        "ui.removeTrackingCodes",
        "Remove Tracking Codes from Links",
        "File › Options",
        r#"{"value"?: bool (default: toggle)} — whether the known tracking codes come off a link from somebody else when the owner opens it or copies its address (on unless turned off). Messages, replies, forwards and saved copies keep the link as it was. An agent reads the original links, and changes this only with the owner's yes. Answers the switch"#,
    ),
    (
        "ui.language",
        "Interface Language",
        "File › Options",
        r#"{"language": "auto"|"en"|"fr"|"de"|"es"|"it"|"nl"|"ro"|"hu"|"pl"|"sl"|"cs"|"zh_CN"|"ka"|"ja"|"he"|"pt_BR"|"pt_PT"|"ko"|"tr"|"fi"|"pseudo"}"#,
    ),
    ("ui.interfaceSize", "Interface Size", "File › Options", r#"{"value": 80-200}"#),
    (
        "ui.previewAttachment",
        "Preview Attachment",
        "Message › Attachments",
        r#"{"id"?: number (the selected message), "index": number (zero-based attachment index)} — preview the file using an installed helper, if supported"#,
    ),
    ("ui.showAttachmentMessage", "Show Message", "Attachments › Message", "{} — return from the attachment view to its message"),
    ("ui.focusSearch", "Search", "Search", "{}"),
    (
        "ui.advancedSearch",
        "Advanced Search",
        "Search",
        r#"{"open"?: bool (open it, or close it; left out: open it when closed, close it when open), "search"?: bool (true: search with what the open panel says, and close it)}"#,
    ),
    (
        "ui.removeAllData",
        "Remove MailCraft's Data from This Computer",
        "File › Info",
        "{} — removes everything MailCraft keeps on this computer, for an installed or a portable copy alike: every account's mail and the settings (the mailbox file and its content, the settings, the logs), the sign-ins remembered in the system's credential store, the downloaded pictures and the opened attachments; then quits. Mail on the servers is not touched. By hand it asks first; never for an agent",
    ),
    (
        "ui.encryptMailbox",
        "Encrypt This Mailbox",
        "File › Info",
        "{} — asks the owner whether the mailbox is to be kept encrypted on this computer from now on, and shows the recovery key. Only the owner's own click: refused for a script, the control channel and an agent (`file.encryption` says whether it is)",
    ),
    (
        "ui.decryptMailbox",
        "Stop Encrypting This Mailbox",
        "File › Info",
        "{} — asks the owner whether the mailbox is to be kept in the clear again. Only the owner's own click: refused for a script, the control channel and an agent",
    ),
    (
        "ui.encryptionLeftovers",
        "Files Left by a Change of Encryption",
        "File › Info",
        "{} — asks the owner whether what a change of the mailbox's encryption left beside it is to be removed or moved aside. Only the owner's own click: refused for a script or an agent",
    ),
    (
        "ui.showRecoveryKey",
        "Show Recovery Key",
        "File › Info",
        "{} — shows the recovery key of an encrypted mailbox to the owner, and to nobody else. Only the owner's own click: refused for a script, the control channel and an agent",
    ),
    (
        "ui.openDataFolder",
        "Open Data Folder",
        "File › Info",
        "{} — shows, in the system's file manager, the folder of the mailbox open now when it is kept outside MailCraft's settings folder, else the settings folder (which holds the mailbox and the settings). Answers {\"opened\": \"mailbox\"|\"settings\"}. Not in the browser; never for an agent",
    ),
    (
        "ui.confirmServers",
        "Confirm Servers",
        "File › Info",
        "{} — the owner's yes to a mailbox opened from a file (File › Open, a double-click, a drop) once they have seen where each of its accounts connects to: until then nothing of it reaches a server (no Send/Receive, its Outbox stays, its changes wait, its rules don't run). Kept for that file while its accounts' addresses and servers stay the same. Asks first, listing the servers. Answers {\"confirmed\": bool, \"accounts\": [string]}",
    ),
    (
        "ui.sync",
        "Send/Receive All Folders",
        "Send / Receive",
        r#"{"account"?: number (required with a password), "password"?: string, "smtpPassword"?: string (the outgoing server's own, when it signs in with details of its own), "quiet"?: bool (nobody asked: no page of a provider's is put in front of the owner, and no dialog)} — an account without a password asks for it (the "password" dialog); one that signs in with Microsoft and is told there that an administrator of its organisation has to approve MailCraft first gets the page that says what to do next (the account dialog's "approval" page, as `ui.approvalHelp` opens it), unless "quiet""#,
    ),
    (
        "ui.cancelSignIn",
        "Cancel Sign-In",
        "Send / Receive",
        "{} — gives up the sign-in, or the administrator's approval, that the browser is open for",
    ),
    ("ui.cancelSync", "Cancel Send/Receive", "Send / Receive", "{}"),
    (
        "ui.replaceStoredMailbox",
        "Replace the Stored Mailbox",
        "File › Info",
        "{} — the browser: writes the mailbox open now over the one kept in this browser's storage, only while that couldn't be read as a mailbox or isn't the one in this window, and no other tab keeps it; with something stored, only after `{\"download\": true}` (or `ui.downloadStoredMailbox`) took a copy that is still what is stored. Answers {\"replaced\": true} (`{\"downloaded\": true}` for the download). Not for a look around (`?sample`, `?empty`); never for an agent",
    ),
    (
        "ui.downloadStoredMailbox",
        "Download the Stored Mailbox",
        "File › Info",
        "{} — the browser: downloads what is kept in this browser's storage now, as it is, while this window doesn't keep it (it couldn't be read as a mailbox, isn't the one in this window, or another tab keeps it) and something is stored; the copy a later replace writes over. Answers {\"downloaded\": true}; never for an agent",
    ),
    (
        "ui.cancelOpen",
        "Cancel Opening the Mailbox",
        "Status bar",
        "{} — stops reading the mailbox File › Open is opening in the background; the one open stays",
    ),
    (
        "ui.moreResultsOnServer",
        "More Results on the Server",
        "Search",
        "{} — asks the server of each Microsoft mailbox the search in view involves for its next 50 results (the owner's click only: never by itself)",
    ),
    (
        "ui.skipSync",
        "Skip",
        "Send / Receive",
        r#"{"account": number} — leaves an account that is waiting its turn out of the Send/Receive under way (Send/Receive Progress); refused for the one running (Stop is for that) and for one that isn't waiting"#,
    ),
    (
        "ui.graphSwitch",
        "Switch to Microsoft Graph",
        "File › Info",
        r#"{"account"?: number} — the page that offers a Microsoft account kept in step by IMAP the switch to Microsoft Graph"#,
    ),
    (
        "ui.switchToGraph",
        "Switch to Microsoft Graph",
        "File › Info",
        r#"{"account"?: number, "answer": "switch"|"switchWithout"|"later"} — the page's answer: switch goes ahead once nothing waits for the IMAP server (a Send/Receive first, when something does), with a copy of the mailbox kept beside it; switchWithout goes ahead at once, leaving what waits for the IMAP server in that copy; later keeps the account on IMAP"#,
    ),
    (
        "ui.allowSharedCalendars",
        "Allow Reading Other People's Calendars",
        "File › Info and File › Open & Export",
        r#"{"account": number (a shared mailbox, or a Microsoft account), "confirmed": true} — the same as `ui.allowSync`, for the account a shared mailbox is opened through (a sign-in's page asks for Calendars.ReadWrite.Shared with everything else; this is for an account that signed in before). Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.allowSync",
        "Keep in Step with Outlook",
        "File › Info",
        r#"{"account": number (a Microsoft account, not a shared mailbox), "confirmed": true, "decline"?: true} — with `decline`, nothing is asked: the owner's no is kept with the account (the window's question does not come again by itself; `account.edit` `askToKeepInStep` turns it back on, File › Info's Ask again asks whatever it says). Otherwise asks the owner, on Microsoft's page in the browser, for everything a sign-in's page asks for today that the account's older sign-in doesn't cover (Microsoft shows only what wasn't given yet): keeping its to-dos, the rules of its server, its automatic replies and its list of categories in step with Outlook (Tasks.ReadWrite, MailboxSettings.ReadWrite) and, for an account that isn't a personal one, reading and sending from the shared mailboxes the owner was given access to and reading the calendars shared with him (Mail.ReadWrite.Shared, Mail.Send.Shared, Calendars.ReadWrite.Shared). One page for all of it; a page that can't have the shared ones is asked again without them. Only an account kept in step through Microsoft Graph (kind microsoft) has its rules and categories kept so: a Microsoft account still on IMAP keeps only its to-dos and its automatic replies in step, and the question names only those. The window asks first, when something finds the sign-in doesn't cover it (the first of the four; a send or a meeting answer from a shared mailbox; a shared mailbox's calendar ticked; a calendar opened by address), and File › Info has "Ask again" (the Categories window "Allow"); a shared mailbox the owner asked to be read opens the page without a question. Until it is allowed, tasks and rules stay on this computer, a change of the automatic replies waits for the answer, the account's categories are read-only here, nothing of a shared mailbox it lacks is read, mail and meeting answers from a shared mailbox wait (nothing goes from the owner's own address instead), and calendars shared with him aren't read. Allowed, all of it goes on at the next look; refused, or when an administrator has to approve first, the window says what to do next. Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.allowTasks",
        "Allow Keeping Tasks in Step with Microsoft To Do",
        "File › Info",
        r#"{"account": number (a Microsoft account), "confirmed": true} — the same as `ui.allowSync` (#661: one page for the to-dos, the rules, the automatic replies and the categories). Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.connectGoogleTasks",
        "Connect Google Tasks",
        "File › Info",
        r#"{"account": number (an account whose to-dos Microsoft doesn't keep, such as a Gmail account with an app password), "confirmed": true} — Proddyt Labs fork: asks the owner, on Google's page in the browser, to let MailCraft read and change his Google Tasks lists and tasks (https://www.googleapis.com/auth/tasks), by itself and never with a mail sign-in; the Google account chosen there must be the account's own address. Allowed, the account is linked (tasks.linkGoogle) and its tasks are kept in step both ways at the next look; its refresh token is kept in the system's credential store, never in the mailbox. A build without a Google registration (MAILCRAFT_GOOGLE_CLIENT_ID and MAILCRAFT_GOOGLE_CLIENT_SECRET when it was built) can't, and says so. Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.connectGoogleKeep",
        "Connect Google Keep",
        "File › Info",
        r#"{"account": number (an account of the owner's own at Google, not a shared mailbox)} — Proddyt Labs fork: opens the box where the owner pastes the oauth_token cookie of Google's sign-in page (accounts.google.com/EmbeddedSetup). The owner types or pastes it there; no command takes it. MailCraft trades it for a Google Keep sign-in kept in the system's credential store, and links the account. Answers {"pending": "keepConnect", "account": number}"#,
    ),
    (
        "ui.disconnectGoogleKeep",
        "Disconnect Google Keep",
        "File › Info",
        r#"{"account": number} — Proddyt Labs fork: forgets the Google Keep sign-in of that account (deleted from the system's credential store). The notes stay on this computer and Google is told nothing; removing the device under Google Account › Security › Your devices takes the access away there. Answers {"account": number, "disconnected": true}"#,
    ),
    (
        "ui.allowRules",
        "Allow Keeping Rules on the Server",
        "File › Info",
        r#"{"account": number (a Microsoft account), "confirmed": true} — the same as `ui.allowSync` (#661: one page for the to-dos, the rules, the automatic replies and the categories). Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.allowSharedSend",
        "Allow Sending from Shared Mailboxes",
        "Send / Receive",
        r#"{"account": number (a shared mailbox, or a Microsoft account), "confirmed": true} — the same as `ui.allowSync`, for the account a shared mailbox is opened through (a sign-in's page asks for Mail.Send.Shared with everything else; this is for an account that signed in before). Until it is allowed, what waits in a shared mailbox's Outbox stays there, and nothing is sent from another address. Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.keepOffline",
        "Mail to Keep Offline",
        "File › Info",
        r#"{"account": number (a Microsoft or Exchange server account, not a shared mailbox, or an IMAP account), "keepOffline": "3d"|"1w"|"2w"|"1m"|"3m"|"6m"|"12m"|"2y"|"5y"|"10y"|"all", "confirmed"?: true} — the slider's: how far back the account's mail (and its shared mailboxes') is kept in full on this computer. Shorter asks first, saying how much space it frees (`account.offlineSize`), unless "confirmed"; then the mail now outside goes back to its headers and preview at once (`account.thinOffline`, a few hundred messages a frame) and its files leave the disk with the next save. It stays on the server. Longer fetches the newly covered mail in the background, newest first. Answers {"account", "keepOffline", "changed": bool}"#,
    ),
    (
        "ui.connectMicrosoft",
        "Connect Calendar and Contacts",
        "File › Info",
        r#"{"account"?: number} — signs in for sending, calendar and contacts through Microsoft"#,
    ),
    (
        "ui.automaticRepliesSignIn",
        "Sign In Again for Automatic Replies",
        "File › Info",
        r#"{"account": number (a Microsoft account)} — signs in again on Microsoft's page in the browser, for an account whose sign-in doesn't read its mailbox's settings or is over; its automatic replies are read again once it is done. Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.allowAutomaticReplies",
        "Allow Changing Automatic Replies",
        "File › Info",
        r#"{"account": number (a Microsoft account), "confirmed": true} — the same as `ui.allowSync` (#661: one page for the to-dos, the rules, the automatic replies and the categories). Answers {"pending": "signIn", "account": number}"#,
    ),
    (
        "ui.checkCalendar",
        "Check Calendar Connection",
        "File › Info",
        r#"{"account"?: number, "confirmed": true} — on the account's real server: makes one appointment called "MailCraft connection check" a year from today in its main calendar, reads it back, changes its time (once as an instant, once said in this computer's time zone), reads it back each time, and deletes it; nothing else is read or changed and nobody is written to. Every step is reported with the server's status and words, in a report dialog ("calendarCheck") and in the log. It asks first; a script says "confirmed": true. Answers {"pending": "calendarCheck", "account"}"#,
    ),
    (
        "ui.categoriesOnServer",
        "Keep Categories on the Mail Server",
        "File › Info › Account Settings",
        r#"{"account": number (an IMAP account), "server": string (the one the question was about: its host, port and sign-in name), "value": bool} — the owner's answer to whether the categories given to the account's mail are kept on its mail server; until a yes, and after a no, they stay on this computer. The owner's own click only: never a script or an agent. `account.list` says the answer (`categoriesOnServer`; null: not asked yet)"#,
    ),
    (
        "ui.davSend",
        "Send My Changes to the Calendar and Contacts Server",
        "File › Info › Calendars and Contacts",
        r#"{"account": number, "about": string (what the question was about: the servers and the sign-in, as a hash), "calendars"?: bool, "contacts"?: bool} — the owner's answer to whether what is changed here in the account's calendars, and in its contacts, is sent to their servers; until a yes, and after a no, they can only be read here. The owner's own click only: never a script or an agent"#,
    ),
    (
        "ui.endMicrosoftSessions",
        "Sign Out of Microsoft Everywhere",
        "The line above the status bar after a Microsoft work or school account is removed",
        "{} — ends every sign-in of the account that was just removed, in every program and browser, through Microsoft's page; asks first. The owner's own click only: never a script or an agent",
    ),
    (
        "ui.connectFavorites",
        "Show Outlook's Favorites",
        "File › Options",
        r#"{"account"?: number} — signs in on Microsoft's page for the two permissions that reading the Favorites of Outlook takes (the mailbox's configuration items, and its folders by name); nothing is written there, ever. Answers {"pending": "signIn", "account"}. When the organisation doesn't let its people give them, the folder pane says so in one line, and nothing else changes"#,
    ),
    (
        "ui.favorites",
        "Outlook's Favorites",
        "Folder › Favorites",
        r#"{"account"?: number, "refresh"?: bool, "answer"?: {"outcome": "read"|"missing"|"notPermitted"|"refused"|"approval"|"failed", "folders"?: [{"path": [string], "kind": string, "root"?: string}], "why"?: string}} — what the folder pane has of the Favorites of an account that signs in with Microsoft. "refresh": true reads them from its server again at the next chance ("Try again"); with "answer" nothing is asked of anybody, and it is taken in as what the host brought (for scripts, and for looking at the pane in each of its states: "approval" is a sign-in that an administrator has to approve first). They are read through Microsoft Graph. Answers {"account", "from": "server"|"mailbox", "own": bool, "directory": "organisation"|"personal"|null, "line": "offer"|"approval"|"refused"|"failed"|null (what the pane says under the Favorites heading), "text": string, "steps": ["copyMessage"|"help"] (the links under that line: `ui.copyAdminMessage`, `ui.approvalHelp`), "favorites": [number]}"#,
    ),
    (
        "ui.copyAdminConsentLink",
        "Copy a Link for Your Administrator",
        "File › Options",
        r#"{"account"?: number} — puts on the clipboard the address of Microsoft's page where an administrator of the account's organisation approves this application, once for everybody, for everything it asks an owner for (mail, calendar, contacts, and reading Outlook's Favorites through Microsoft Graph). The address names the application, the organisation's directory when it is known and those permissions, and nothing else; nothing is opened and nothing is sent. Answers {"account", "url"}. (The window's own links copy a whole message with it: `ui.copyAdminMessage`.)"#,
    ),
    (
        "ui.approvalHelp",
        "What to Do When Your Organisation Has to Approve MailCraft",
        "File › Info",
        r#"{"account"?: number} — opens the page that says what to do when an organisation lets only an administrator approve a new program: in Add Account, while it is at its sign-in with Microsoft, its own page for it (the sign-in that is waiting goes on waiting); for an account that exists (the one named, else the first that signs in with Microsoft), a dialog with the same page. Nothing is asked of anybody. Answers {"dialog": "account", "page": "approval", "account": number (0: the one being set up)}"#,
    ),
    (
        "ui.copyAdminMessage",
        "Copy a Message for My Administrator",
        "File › Info",
        r#"{"account"?: number} — puts on the clipboard a short, plain message for an administrator of the organisation: what MailCraft is, that it needs their approval once for the organisation, the address of Microsoft's page for that (the one `ui.copyAdminConsentLink` copies), and that their browser may show a page that can't be reached afterwards. Nothing of the owner is in it, nothing is opened and nothing is sent; the status bar says it was copied. For the account named; else the one Add Account is signing in; else the first that signs in with Microsoft. Answers {"account", "url", "text"}"#,
    ),
    (
        "ui.adminConsent",
        "I'm an Administrator: Approve MailCraft for My Organisation",
        "File › Info",
        r#"{"account"?: number} — opens Microsoft's admin-consent page in the system's browser, for this application and everything it asks an owner for, for the organisation's directory when it is known, and waits for the page to come back to this computer with a yes or a no. Approved: Add Account says so and goes on to the sign-in by itself; an account that exists signs in again (`ui.signInAgain`). Refused: what Microsoft answered is said. A sign-in that Add Account was waiting for gives way to it. Answers {"pending": "adminConsent", "account": number (0: the one being set up)}; `ui.cancelSignIn` gives it up"#,
    ),
    (
        "ui.signInAgain",
        "Try Signing In Again",
        "File › Info",
        r#"{"account"?: number} — "Try again", once an administrator has approved: Add Account starts its sign-in with Microsoft afresh (answers {"pending": "signIn", "account": 0}); an account that exists asks once more for what was refused for want of an approval: reading its Favorites in Outlook when the folder pane says they wait on an administrator (as `ui.connectFavorites`), and otherwise its sign-in, by Send/Receive (as `ui.sync`)"#,
    ),
    (
        "ui.dismissReminder",
        "Dismiss Reminder",
        "Reminders",
        r#"{"event": number, "occurrence": "YYYY-MM-DDTHH:MM"} | {"all": true} — dismissed on this computer; the reminder of an event of a Microsoft account's own calendars is dismissed on its server too (`calendar.dismissReminder`, #2860), so that Outlook doesn't raise it again. The owner's alone: never an agent's"#,
    ),
    (
        "ui.snoozeReminders",
        "Snooze Reminders",
        "Reminders",
        r#"{"minutes": 1-10080, "event"?: number, "occurrence"?: string (default: all that are showing)} — put off on this computer for this run; the reminder of an event of a Microsoft account's own calendars is put off on its server too (`calendar.snoozeReminder`, #2860). The owner's alone: never an agent's"#,
    ),
    ("ui.microsoftClientId", "Microsoft Application ID", "File › Options", r#"{"value": string (empty: the build's own)}"#),
    ("ui.googleClientId", "Google Desktop Application ID", "File › Options", r#"{"value": string (empty: the build's own)}"#),
    (
        "ui.rememberSignIn",
        "Remember Passwords and Sign-Ins",
        "File › Options",
        r#"{"value"?: bool (default: toggle), "forgetNames"?: bool (by the owner alone, while it is off: no longer keep track of the entries that couldn't be removed)}"#,
    ),
    ("ui.closeToTray", "Close to system tray", "File › Options › General", r#"{"value"?: bool (default: toggle)}"#),
    (
        "ui.dockBadge",
        "Show the unread count on the Dock icon",
        "File › Options › General",
        r#"{"value"?: bool (default: toggle)} — macOS: the number of unread messages in the Inboxes of your own server accounts (not shared mailboxes, online archives or local accounts) on MailCraft's icon in the Dock (on unless turned off); the switch is kept on other systems and shows nothing there. Answers the switch"#,
    ),
    (
        "ui.importPrivateKey",
        "Import Your Certificate or Key",
        "File › Options › Security",
        r#"{"format": "smime"|"openpgp"} — opens the file picker for a .p12/.pfx (S/MIME) or an OpenPGP secret key, then a dialog that asks for the .p12's passphrase in the window; the file and the passphrase go to the desktop program's key store and never through a command. Window only, never for an agent"#,
    ),
    (
        "ui.removePrivateKey",
        "Remove Your Imported Key",
        "File › Options › Security",
        r#"{"fingerprint": string, "confirmed"?: true} — deletes a key imported in File › Options › Security from the system's credential store; asks first. Window only, never for an agent"#,
    ),
    (
        "ui.refreshOwnKeys",
        "Refresh Your Certificates and Keys",
        "File › Options › Security",
        "{} — looks for the owner's certificates and keys again (and GnuPG's fully trusted keys). Window only, never for an agent",
    ),
    (
        "ui.importPublicKey",
        "Import a Public Key",
        "File › Options › Security",
        "{} — opens the file picker for a Public key (an X.509 certificate or an OpenPGP Public key), which `keys.import` keeps. Window only (an agent passes `data` to `keys.import`)",
    ),
    (
        "ui.verifyKey",
        "Verify a Public Key",
        "File › Options › Security",
        r#"{"address": string, "fingerprint": string} — the dialog that shows an OpenPGP key's whole fingerprint, to compare with the one its owner gives another way, and marks it Verified on the owner's word. Window only, never for an agent"#,
    ),
    (
        "ui.markKeyVerified",
        "Mark Key Verified",
        "File › Options › Security",
        r#"{"address": string, "fingerprint": string, "verified": bool} — the Verify dialog's buttons: refused unless that dialog is open for that very key. Window only, never for an agent"#,
    ),
    (
        "ui.desktopAlerts",
        "Desktop Alerts",
        "File › Options",
        r#"{"newMail"?: bool, "reminders"?: bool} — whether the system shows a desktop alert when new mail arrives in an Inbox of your own accounts while the window isn't in front, and for each reminder as it falls due (both on unless turned off). Nothing else is changed, and no alert is shown by this. Answers the two switches"#,
    ),
    (
        "ui.privateTitles",
        "Hide Names and Subjects in Titles and Alerts",
        "File › Options",
        r#"{"value"?: bool (default: toggle)} — leaves the subject, the sender, an appointment's title and place, and the account's name out of window titles and desktop alerts (off unless turned on). Answers the switch"#,
    ),
    ("ui.open", "Open Mailbox", "File › Open & Export", "{}"),
    ("ui.import", "Import", "File › Open & Export", "{}"),
    ("ui.attach", "Attach File", "Message › Include", "{}"),
    (
        "ui.openDraftAttachment",
        "Open Draft Attachment",
        "Message › Include",
        r#"{"compose": id, "index": zero-based, "confirmed"?: bool} — open a copy of the attachment in that draft, or download it in the browser"#,
    ),
    (
        "ui.openPicture",
        "Open Picture",
        "Reading Pane",
        r#"{"src"?: string (a `cid:` address), "id"?: number, "data"?: string (base64), "with"?: bool} — open a picture the message shows with the computer's program for pictures, or with `"with": true` with the program the owner picks in the system's window (where it has one); in the MailCraft window only, never for an agent"#,
    ),
    ("ui.toggleFolder", "Expand or Collapse Folder", "Folder", r#"{"id": number}"#),
    (
        "ui.openWindow",
        "Open in a Window of Its Own",
        "Window",
        r#"{"message": number} | {"event": number, "proposed"?: {"start": "YYYY-MM-DDTHH:MM", "end": same} (another time, as somebody proposed it, put into the fields: nothing is changed or sent until the window sends it)} | {"compose": number (a message being written, as `ui.inspect` lists it under `beingWritten`: as compose.popOut does)} | {"new": "appointment"|"meeting", "start"?: "YYYY-MM-DDTHH:MM", "end"?: same, "allDay"?: bool, "calendar"?: number, "title"?: string, …the other fields of calendar.new} — a draft opens ready to be written in, in a window of its own; a new appointment or meeting is made when its window is saved. At most 12 windows of their own are open at a time"#,
    ),
    (
        "ui.closeWindow",
        "Close Window",
        "Window",
        r#"{"window": number} | {"message": number} | {"event": number} | {"compose": number} | {"all": true} (default: the one in front), "save"?: true, "discard"?: true — closes without asking, also an appointment with unsaved changes. A window with a message being written closes with its message, and needs `save` (it goes to Drafts first) or `discard` (it closes as it was last saved): neither, or both, is an error and closes nothing"#,
    ),
    (
        "ui.moveWindowMessage",
        "Move to Folder",
        "Window",
        r#"{"folder": number, "window"?: number (default: the message-file window in front)} — files the message of a window that shows a message file (an .eml the system opened: it is in no folder until now) into `folder`; the mailbox gains that one message and the window is about it from then on. Answers {"window", "message"}. Never for an agent"#,
    ),
    (
        "ui.saveWindowMessage",
        "Save Message File As",
        "Window",
        r#"{"window"?: number (default: the message-file window in front), "path"?: string} — writes the file of a window that shows a message file to `path`; without one, answers {"name", "bytes", "data" (base64)}. Never for an agent"#,
    ),
    (
        "ui.openWindowAttachment",
        "Open",
        "Window",
        r#"{"window"?: number (default: the message-file window in front), "index": number, "confirmed"?: true} — opens attachment `index` of the message of a window that shows a message file (an attached message opened, or an .eml the system opened) as an attachment of the mailbox is opened: a program is refused, a kind that asks first needs `confirmed`, and an attached message opens in a window of its own. Answers {"name", "opened"} or {"window", "opened"}. Never for an agent"#,
    ),
    (
        "ui.saveWindowAttachment",
        "Save As",
        "Window",
        r#"{"window"?: number (default: the message-file window in front), "index": number, "path"?: string} — writes attachment `index` of the message of a window that shows a message file to `path`; without one, answers {"name" (made safe; an attached message's ends in .eml), "bytes", "data" (base64)}. Never for an agent"#,
    ),
    (
        "ui.saveAllWindowAttachments",
        "Save All Attachments",
        "Window",
        r#"{"window"?: number (default: the message-file window in front), "path"?: string (a folder)} — saves the files of the message of a window that shows a message file into `path`, under their safe names, numbered where two are the same and never over a file there; without one, answers {"saved", "files": [{"index", "name", "data"}]}. Never for an agent"#,
    ),
    (
        "ui.eventWindow",
        "Appointment Window",
        "Window",
        r#"{"window"?: number (default: the appointment or meeting window in front), "page"?: "appointment"|"scheduling" (a meeting's Find a Time page), "recurrence"?: bool (open or close its Appointment Recurrence dialog), "do"?: "save"|"saveAndClose"|"send"|"close" — as its keys and its close button do: closing asks first when something isn't saved, and nothing is sent to anybody without the owner's yes; "freeBusy"?: {"people": [{"email", "busy": [{"start": seconds, "end": seconds, "showAs"}], "error"?: string}]} — a stand-in for the server's answer about the people invited, for Find a Time} — answers {"window", "event", "page", "meeting", "dirty", "recurrence", "asking", "importance": "low"|"normal"|"high", "online": bool (it is, or is to be, a Teams meeting), "joinUrl": string (the link to join by, when its server gave one: data, never followed by itself), "scheduling"?: {"day", "start", "end", "rows", "known", "unknown", "bars", "pending", "note"}}"#,
    ),
    (
        "ui.unsubscribeMany",
        "Unsubscribe from Their Lists",
        "Message",
        r#"{"ids"?: [number] (default: the selected messages; `id` and any other key refused; an agent names them), "mail"?: [number] (the requests by mail to write: 20 at most, each one of these messages' requests by mail, else refused; absent, null or [], none)} — each sender of the messages once, after the owner's yes to a question that lists each request by mail with its address and subject, as `mail.unsubscribeMany` says: one click goes to each list's server in turn (desktop; each message's bar then says what came of it), each request by mail named in `mail` goes to the Outbox on its own, a list that unsubscribes on its own page is left to its message's bar; answers {"oneClick", "mail", "pages", "leftOut"}: the counts"#,
    ),
    (
        "ui.unsubscribe",
        "Unsubscribe",
        "Message",
        r#"{"message"?: number (default: the selected message)} — as its List-Unsubscribe headers say, after the owner's yes: one click posts to the list's server (desktop), by mail puts the request in the Outbox (`mail.unsubscribe`), a web page opens in the browser; answers {"message", "way", "started"? (oneClick: the answer comes later, on the bar above the message), "sent"? (mail), "url"? (page)}. Refused for mail its server doesn't vouch for, or with a sender warning"#,
    ),
    (
        "ui.downloadPictures",
        "Download Pictures",
        "Message",
        r#"{"message"?: number (default: the selected message)} — its pictures from the web, until the app closes"#,
    ),
    (
        "ui.alwaysDownloadPictures",
        "Always Download Pictures from Sender",
        "File › Options",
        r#"{"sender": address} | {"domain": name (what follows the @; everybody at that domain)} | {"message"?: number} (its sender), "value"?: bool (default: true; false forgets the sender or the domain)"#,
    ),
    ("ui.downloadPicturesAutomatically", "Download Pictures in Mail Automatically", "File › Options", r#"{"value"?: bool (default: toggle)}"#),
    ("ui.downloadPicturesFromContacts", "Download Pictures in Mail from Contacts", "File › Options", r#"{"value"?: bool (default: toggle)}"#),
    (
        "ui.keepPictures",
        "Keep Downloaded Pictures on This Computer",
        "File › Options",
        r#"{"value"?: bool (default: toggle)} — on (the default): pictures from the web, and sender images, are kept on disk for up to 30 days; off: nothing is written to disk; held in memory only while the program runs, and fetched again when next needed, so their server may see more openings. What is already kept stays until Clear Downloaded Pictures"#,
    ),
    (
        "ui.readOrganisation",
        "Read Your Organisation from the Server",
        "File › Options",
        r#"{"account"?: number (default: every Exchange server account)} -- asks the account's Exchange server again what else its mailbox takes mail at (the proxy addresses of its own entry in the Offline Address Book, else a look-up of its own address), at once, or once a download under way has come; an `account` that names no Exchange server account is refused: those addresses count as the owner's own, and their domains as the organisation's, for the External tag and the send warnings (mail.organisation). Not while working offline"#,
    ),
    (
        "ui.senderImages",
        "Show Sender Images",
        "File › Options",
        r#"{"value"?: bool (default: toggle)} — the pictures of the senders you know (your contacts, and whoever mail in Sent Items went to), and of those whose mail's pictures are downloaded (for all mail, the sender, the domain or the message), in the message list, from Gravatar, else their domain's icon from favicon.im or Google; never for mail in Junk E-mail"#,
    ),
    (
        "ui.retryPictures",
        "Try Downloading Pictures Again",
        "Message",
        r#"{"message"?: number (default: the selected message)} — asks once more for those of its pictures that couldn't be downloaded"#,
    ),
    (
        "ui.downloadPicturesUnencrypted",
        "Download Pictures Without Encryption",
        "Message",
        r#"{"message"?: number (default: the selected message)} — asks by plain http for those of its pictures whose address is an http one and that couldn't be downloaded over https, this once; asks first. Never for an agent"#,
    ),
    (
        "ui.clearPictureCache",
        "Clear Downloaded Pictures",
        "File › Options",
        "{} — forgets the pictures from the web that are kept, on this computer's disk and in memory; they are downloaded again when a message that may show them is read",
    ),
    (
        "ui.copySelection",
        "Copy Selected Text",
        "Message",
        r#"{"pane": true} | {"window": number} (default: where the keys go) — the text selected in a message being read, to the clipboard as plain text and HTML; a lone picture goes as the picture (answer {"picture":true,"bytes":n}), else {"chars":n}"#,
    ),
    (
        "ui.selectAllInMessage",
        "Select All Text in Message",
        "Message",
        r#"{"pane": true} | {"window": number} (default: where the keys go) — the whole body of the message being read"#,
    ),
    (
        "ui.copyDiagnostics",
        "Copy Diagnostics",
        "Help",
        r#"{} — the version, the platform and the end of the program's log, with addresses, names, paths, hosts, links, ids and quoted text taken out, to the clipboard for a problem report. Nothing is sent"#,
    ),
    (
        "ui.reportProblem",
        "Report a Problem",
        "Help",
        r#"{"what": string, "title"?: string, "expected"?: string, "via"?: "github" (the default) | "send", "username"?: string (send), "diagnostics"?: bool, "path"?: string (github: where the diagnostics file is saved), "open"?: bool (default true)} — by hand without `what`: the Report a Problem window. send: the window, filled in with the title, what was typed and the GitHub username, for the owner to read and send with Send report; nothing is sent (only the owner's own click sends a report, never a script or an agent). Answers {"via": "send", "draft": true, "sent": false}. github: opens the repository's new-issue page in the system's browser, filled in with the title, what was typed, the version and the platform, and nothing else (never the diagnostics, never more than 8,000 characters: text that doesn't fit is refused); with `diagnostics`, the same text as `ui.copyDiagnostics` is saved to `path` (without one it is answered as `name` and `data`), to attach on the page. `open: false` only answers what would be opened. MailCraft posts nothing itself. Answers {"via", "url", "length", "saved"?, "name"?, "data"?}"#,
    ),
    (
        "ui.copyLinkAddress",
        "Copy Link Address",
        "Message",
        r#"{"url": string, "original"?: bool} — a link's address (http, https, mailto or tel) to the clipboard, without its tracking codes while `ui.removeTrackingCodes` is on; `original` copies it as written"#,
    ),
    (
        "ui.checkForUpdates",
        "Check for Updates",
        "File › About",
        r#"{} — asks GitHub once which is the newest release of MailCraft (nothing about the owner or their mail is sent; nothing is downloaded or installed). A script or an agent may ask only while the owner has the daily check on (`ui.updateCheck`); otherwise refused: "The owner hasn't allowed update checks." Answers {"pending": "updateCheck", "version"}; a newer version is then said in the status bar and in File › About"#,
    ),
    (
        "ui.updateCheck",
        "Check for New Versions",
        "File › About",
        r#"{"value"?: bool (default: toggle)} — whether MailCraft asks GitHub once a day which is the newest release (off until the owner turns it on). Answers {"value", "setting": "notAsked"|"on"|"off", "asked": number, "version", "newer": {"version", "security", "page"}|null, "checking": bool, "install": {"value": bool, "setting": "on"|"off"|"needsCheck"|"organisation"|"notThisCopy", "downloading": bool, "downloaded": version|null}}"#,
    ),
    (
        "ui.updateInstall",
        "Install Updates Automatically",
        "File › About",
        r#"{"value"?: bool (default: toggle)} — whether a copy that updates itself (the Windows .msi, the macOS app, a Linux AppImage) downloads a newer release by itself while the daily check is on, and checks it by the release's own signature (on unless the owner turns it off). Refused when the organisation has turned it off ("Turned off by your organisation") and for a copy that doesn't update itself. Agents and scripts can't start a download. Answers what `ui.updateCheck` answers"#,
    ),
    (
        "ui.restartToUpdate",
        "Restart to Update",
        "Status bar · File › About",
        r#"{} — once a newer version has been downloaded and checked by its release signature: closes the window as quitting does (what is being written is asked about, Send/Receive stops, the mailbox is saved), installs the new version and starts it. The owner's click only: refused for agents and the control channel ("Restart to update is the owner's click."). Not pressed, the new version is installed when MailCraft is quit. MailCraft never restarts by itself"#,
    ),
    (
        "ui.goBackVersion",
        "Go Back to the Previous Version",
        "Above the status bar",
        r#"{} — offered when a newly installed version didn't start twice running and the one it replaced is kept: closes the window as quitting does, puts the kept version back (and the mailbox file as it was before the new version changed its format, when it did) and starts it; the version gone back from is never installed by itself again. The owner's click only: refused for agents and the control channel"#,
    ),
    (
        "ui.dismissKeptUnsavedNotice",
        "Dismiss Kept Mailbox Notice",
        "Above the status bar",
        r#"{} — puts away the line that says which new file the mailbox was kept in when MailCraft last closed, its own place being another's by then. The file stays. Answers {"dismissed": bool}"#,
    ),
    (
        "ui.dismissSettingsNotice",
        "Dismiss Settings Notice",
        "Above the status bar",
        r#"{} — puts away the line that says the settings file couldn't be read at start, so MailCraft started with its own settings (for this run). Answers {"dismissed": bool}"#,
    ),
    (
        "ui.dismissSoftwareNotice",
        "Dismiss Software Drawing Notice",
        "Above the status bar",
        r#"{} — puts away the line that says the window is drawn by the processor, not the graphics card, which uses a lot of processor time; said once, kept in the settings. Answers {"dismissed": bool}"#,
    ),
    (
        "ui.dismissUpdateNotice",
        "Dismiss Update Notice",
        "Above the status bar",
        r#"{"notice": "installsItself" | "didntStart"} — puts away the line that says MailCraft now installs its updates itself (said once), or the offer to go back to the previous version (kept for this run)"#,
    ),
    (
        "ui.dropOnModule",
        "Make an Item from a Message",
        "Module bar",
        r#"{"module": "calendar"|"tasks"|"people", "ids": [number] (messages let go over its icon; the first that is still there is used)} — opens a new appointment, task or contact filled in from the message, as `mail.itemFromMessage` fills it in, in the window; nothing is made until it is saved there. A message of which only the server's short preview is here is downloaded first. Answers {"opened": "event"|"task"|"contact", "message"}"#,
    ),
    (
        "ui.toggleCalendarGroup",
        "Expand or Collapse Calendar Group",
        "Calendar",
        r#"{"group": string (its heading in the list of calendars), "value"?: bool (true: folded away; default: the other way than it is)}"#,
    ),
    (
        "ui.calendarCopy",
        "Copy",
        "Calendar",
        r#"{} — Copy: the whole of what is selected in the Calendar onto the calendar's clipboard, for Paste at a picked time, leaving the items where they are. Answers {"items": n, "cut": false} and nothing else. Refused with any parameter, with no Calendar in front of the window, behind a question, File's pages or an open menu, and with nothing selected"#,
    ),
    (
        "ui.calendarCut",
        "Cut",
        "Calendar",
        r#"{} — Cut: the selected Calendar items onto its clipboard, left in place until Paste moves them. Answers {"items": n, "cut": true}. Refused with parameters, without the Calendar in front, behind a question, File page or menu, or with nothing selected"#,
    ),
    (
        "ui.calendarPaste",
        "Paste",
        "Calendar",
        r#"{} — Paste: what Copy or Cut put on the calendar's clipboard, at the time picked in the grid, moving it when it was a cut. Answers {"items": n, "cut": bool} once it is done, and nothing else. Refused with any parameter, without the Calendar in front, behind a question, File page or menu, with nothing on the calendar's clipboard, and with no time picked. The owner's own Paste (the ribbon, a menu, command search) asks what a paste asks first (which of a series is meant, who is written to) and answers {"pending": "confirm"} while the question is up; it is the owner's own move of what was cut, as a drag is, also of an appointment open in a window of its own. Through the control channel it never asks: a paste that would ask, or would move an appointment whose window has unsaved changes, is refused. Never for an agent"#,
    ),
    (
        "ui.joinMeeting",
        "Join Online Meeting",
        "Meeting › Teams Meeting",
        r#"{"event"?: number (default: the selected item)} — opens the link to join an online meeting by in the system's browser. The link comes from the meeting's server: only an https address is opened, and only on this command"#,
    ),
    (
        "ui.findInvitation",
        "Look for This Meeting on the Calendar",
        "Meeting › Respond",
        r#"{"message"?: number (default: the selected message)} — asks the account's server for the days round the meeting a message invites to, when the calendar here doesn't have it yet"#,
    ),
];

/// A password no server called wrong, that the owner typed another in place of (#2804).
struct OlderPassword {
    /// What it was for: the credential store's name of it, and the server and the user name.
    key: (String, String),
    password: mailcraft_model::secret::Secret,
    /// The waits its servers' noes had begun.
    waits: Vec<mailcraft_model::SignInWait>,
}

/// The application.
pub struct MailApp {
    /// The files inside the attached message whose chip menu is open (#3026), as last read.
    attached_files: attached_files::Listing,
    /// What attached messages named `message.eml` are shown as (#3112), read once for their bytes.
    attached_names: attached_files::Names,
    attachment_selection: Option<attachment_preview::Selection>,
    attachment_preview: Option<attachment_preview::Preview>,
    pending_attachment_preview: Option<attachment_preview::Click>,
    /// The message waiting to be marked read ([`mailcraft_engine::Session::read_waiting`]) and the
    /// time of the frame it was first seen waiting in (#1757).
    read_wait: Option<((Id, u64), f64)>,
    pub session: Session,
    /// The system's certification authorities for mail, read off the window's thread by the host
    /// (#30): handed to the session when they come, and the window never waits for them.
    pub trust_anchors_arriving: Option<std::sync::mpsc::Receiver<Vec<Vec<u8>>>>,
    /// The GIFs being downloaded for pictures pasted as a still frame (`web_gif`).
    pub(crate) gifs_arriving: Vec<web_gif::Arriving>,
    /// How many rows of the list may still have their Digital signature checked this frame, and
    /// whether one was left for the next (#30: the list never checks many in one frame).
    pub(crate) row_checks_left: u32,
    pub(crate) row_checks_wanted: bool,
    /// The owner's own keys and the work on them under way (#30, File › Options › Security).
    pub(crate) security: security::State,
    /// What Encrypt will do to the message being written, worked out for the lines and keys it
    /// was (`encryption::shown`): the keys aren't read again every frame.
    pub(crate) encryption_shown: Option<(u64, mailcraft_engine::cmd::encrypting::Will)>,
    pub ui: UiState,
    /// Words ignored for this run (Ignore All). Not saved. Capped at the custom dictionary's limit.
    pub(crate) spelling_ignored: std::collections::BTreeSet<String>,
    /// Bumped when as-you-type, the default language, the custom dictionary, Ignore All or the
    /// ignore switches change, so a cached check is done again.
    pub(crate) spelling_rev: u64,
    pub services: Services,
    pub dialog: Option<dialogs::Dialog>,
    /// The dialog that is to take the place of a form with changes that aren't saved, while the
    /// owner is asked about them ([`MailApp::set_dialog`]).
    pub(crate) dialog_next: Option<dialogs::Next>,
    /// The contacts picked together in the People list with Ctrl (⌘ on a Mac) and a click, the
    /// selected one among them; empty when one contact alone is selected. The window's own: a
    /// command is given the ids (Merge Contacts…, #506).
    pub people_picked: Vec<Id>,
    pub status_msg: Option<(String, f64)>,
    /// macOS: the window has no title bar; leave room for the traffic lights.
    pub integrated_titlebar: bool,
    /// The search box's text while it is being typed.
    pub(crate) search_text: String,
    pub(crate) search_focus: bool,
    /// Advanced Search, while its panel is open under the search box (#329).
    pub(crate) advanced_search: Option<advanced_search::Panel>,
    /// The panel put aside while Save as a favorite asks for a name. Cancel puts it back.
    pub(crate) advanced_search_held: Option<advanced_search::Panel>,
    /// Whether the title bar had room for the search box when it was last drawn.
    pub(crate) search_box_shown: bool,
    /// Compose ids already offered to Edit original on open, so a refusal is not tried every frame.
    pub(crate) quote_auto_edited: std::collections::HashSet<u64>,
    /// Compose ids the owner opened (Reply, Forward, a draft): only those fold the original in
    /// when Edit the original is on. An agent or a script leaves the original as it is.
    pub(crate) quote_owner_opened: std::collections::HashSet<u64>,
    /// Compose ids an agent or a script started: opening one later still leaves the original,
    /// so a later `compose.set` of the body cannot wipe it.
    pub(crate) quote_agent_started: std::collections::HashSet<u64>,
    /// Draft ids an agent or a script started: closing and opening one later still leaves the
    /// original, even though the compose id is new.
    pub(crate) quote_agent_drafts: std::collections::HashSet<Id>,
    /// The message being written whose body takes the keyboard back at its next frame (after a
    /// ribbon button or a dialog changed its text), by its id (#286).
    pub(crate) body_focus_wanted: Option<u64>,
    /// The owner opened this forward and has yet to type its recipients.
    pub(crate) recipient_focus_wanted: Option<u64>,
    /// The signature open in File › Signatures is to take the keyboard back at its next frame,
    /// after its formatting bar or a dialog changed its text (#1552, #580).
    pub(crate) signature_focus_wanted: bool,
    /// File › Signatures was on screen in the last frame: leaving it saves and closes the open
    /// signature.
    signatures_shown: bool,
    /// What is typed in File › Options' Date format and not yet taken, with the format it was
    /// typed over (#2868).
    pub(crate) date_format_draft: Option<(String, String)>,
    /// What File › Signatures last said of a picture (a refusal, or that it was made smaller).
    signature_note: Option<signatures::Note>,
    pub(crate) signature_file_preview: Option<(String, String, Result<mailcraft_model::Signature, String>)>,
    pub(crate) signature_file_history: signature_files::History,
    /// File › Signatures › Rename: the name being typed for a signature, until it is kept.
    signature_rename: Option<signatures::Rename>,
    /// The last input the window was given, by kind only (never what was typed), for
    /// `ui.inspect`: what a script looks at when typing or the keyboard goes astray.
    pub(crate) input_trail: std::collections::VecDeque<String>,
    /// The message list should scroll to the selected row (after a keyboard move).
    pub(crate) reveal_selection: bool,
    /// The list was rearranged (#1511): the scroll to the selected row puts it in the middle of
    /// the list, not at the nearest edge as for a move from the keyboard.
    pub(crate) reveal_centered: bool,
    /// The rows the message list was last drawn from, the selection then (its messages, and those
    /// picked as their conversation) and what the rows drew selected: worked out again only when
    /// one of them changes, not at every frame (#503).
    pub(crate) drawn: Option<(std::sync::Weak<Vec<mailcraft_engine::list::Row>>, Vec<Id>, Vec<Id>, std::sync::Arc<mailcraft_engine::Drawn>)>,
    /// The rows the number of items listed was last counted from, and that number
    /// ([`MailApp::listed_in`]): the status bar and the list's header ask at every frame.
    pub(crate) listed_count: Option<(std::sync::Weak<Vec<mailcraft_engine::list::Row>>, usize)>,
    /// The rows of the message list that fit in it as last drawn: what Page Up and Page Down move
    /// by (#426).
    pub(crate) list_page_rows: usize,
    /// Passwords typed this session, per account. Never saved.
    passwords: std::collections::HashMap<Id, mailcraft_model::secret::Secret>,
    /// The outgoing (SMTP) server's own passwords typed this session, per account, for an account
    /// that gives it sign-in details of its own (#1089). Never saved here.
    outgoing_passwords: std::collections::HashMap<Id, mailcraft_model::secret::Secret>,
    /// The password an account had when the owner typed another for its incoming server, or its
    /// `outgoing` one, until a server takes the new one: no server called it wrong (#2804).
    older_passwords: std::collections::HashMap<(Id, bool), OlderPassword>,
    /// The passwords of the calendar and contacts servers of the accounts, in memory for the
    /// session, by account and **origin** ([`mailcraft_model::origin_of`]): one origin's is never
    /// sent to, or lent to, another's (#209). Dropped with the account's other secrets, and with
    /// an origin's when the server changes.
    /// (A write of one to the credential store asks [`MailApp::dav_forget_pending`] first.)
    pub(crate) dav_passwords: std::collections::HashMap<(Id, String), mailcraft_model::secret::Secret>,
    /// Threads removing calendar and contacts passwords from the credential store, each with what
    /// it confirmed gone ([`MailApp::poll_dav_forgetting`]).
    /// (With the names each was started for.)
    dav_forgetting: Vec<(Receiver<(Vec<String>, Option<StoreTrouble>)>, Vec<String>)>,
    /// Names waiting for one of those threads.
    dav_forget_queue: Vec<String>,
    /// Of those, the names of a remembered password a server refused: removed although the
    /// settings still give them.
    dav_forget_refused: std::collections::HashSet<String>,
    /// The folders of an Exchange server account the last run could not read (named as the owner
    /// knows them; no id), for File › Info. Not saved.
    pub(crate) ews_unreadable: std::collections::HashMap<Id, Vec<String>>,
    /// How the last run of each Exchange server account signed in (`basic` or `ntlm`), for File ›
    /// Info. Not saved.
    pub(crate) ews_signed_in: std::collections::HashMap<Id, String>,
    /// The fingerprint of the certificate an Exchange server account's server showed that needs
    /// the owner's say (its last run stopped at it), for File › Info. Not saved.
    pub(crate) ews_certificate: std::collections::HashMap<Id, String>,
    /// [`mailcraft_engine::Session::openings`] when the secrets in memory were last checked
    /// against the mailbox they belong to.
    secrets_opening: u64,
    /// What the credential store gave back for each key this session, read in the background
    /// ([`secret_read`]); only what was found. The window asks this, never the store.
    secret_cache: std::collections::HashMap<String, mailcraft_model::secret::Secret>,
    /// The client secrets typed this session for accounts that sign in with an own identity
    /// provider (0: the account being set up), each with the settings it was typed for
    /// ([`mailcraft_model::OAuth::binding`]): used only with those, never with a provider's
    /// changed settings (#1844 review). Never saved; redacted from `Debug`.
    pub(crate) client_secrets: std::collections::HashMap<Id, (String, mailcraft_model::secret::Secret)>,
    /// The background read of the store under way, with the opening it was started for.
    secret_read: Option<(u64, std::sync::mpsc::Receiver<secret_read::SecretRead>)>,
    /// The opening, and whether remembering was on, when the store was last read by itself.
    secrets_asked: Option<(u64, bool)>,
    /// The host keeps the settings in a file: the part of them that names people and places is
    /// encrypted there ([`private_settings`]).
    pub seal_settings: bool,
    settings_seal: private_settings::Seal,
    /// The names of the entries noted when a forget of them all began ([`MailApp::secrets_forgotten`]).
    secrets_noted: Vec<String>,
    /// The names a forget went over while [`Self::secret_read`] was under way: what the read brings
    /// of them is from before.
    read_forgotten: std::collections::HashMap<String, Overtaken>,
    /// Send/Receive the owner asked for, held until the store has answered, with its account as it
    /// was then: a password typed for it goes to no other ([`secret_read`]).
    sync_after_secrets: Vec<(Value, Option<Box<mailcraft_model::Account>>)>,
    /// The open mailbox came from a file whose servers nobody has confirmed: nothing of it
    /// reaches a server ([`unconfirmed`]).
    pub(crate) unconfirmed: bool,
    /// The window started on a mailbox the browser's storage kept while it was unconfirmed
    /// ([`MailApp::hold_kept_unconfirmed`]): one from a file, not the owner's own.
    kept_unconfirmed: bool,
    /// How many changes that came with a mailbox file wait ([`unconfirmed`]), at the session's
    /// revision they were counted at.
    held_changes: Option<((u64, u64), usize)>,
    /// The opening whose accounts were last looked at for an address two of them have: the
    /// mailbox the window started with is looked at too (AU3-03).
    shared_address_judged: Option<u64>,
    /// The opening of the mailbox whose servers' last words were put among the problems (#2804).
    sign_in_troubles_said: Option<u64>,
    /// The settings file couldn't be read at start, and the line saying so hasn't been put away
    /// ([`settings_notice`]).
    pub settings_unread: Option<settings_notice::SettingsUnread>,
    /// The window is drawn by the processor, not the graphics card (the host says so at start):
    /// said once, and the window's own repaints are held to a few a second ([`software`]).
    pub software_drawing: bool,
    /// The jobs that reach servers, put aside while the mailbox is unconfirmed.
    pub(crate) held: unconfirmed::Held,
    /// The file the window started with (the owner's own mailbox, or the one `--mailbox` named),
    /// which is never unconfirmed.
    pub(crate) own_mailbox: Option<String>,
    /// Why the system's credential store couldn't be used this session, once that has been found
    /// out; the owner has been told.
    pub(crate) secrets_trouble: Option<StoreTrouble>,
    /// What signing in on a provider's page brought back this session, per account. Never saved.
    tokens: std::collections::HashMap<Id, Tokens>,
    /// Microsoft Graph tokens obtained this session, per account. Never saved.
    pub(crate) graph_tokens: std::collections::HashMap<Id, Tokens>,
    /// What Graph is doing for an account before its mail is synchronised: the account, whether
    /// nobody asked, whether the calendar and contacts were asked for, and the answer to come.
    /// And the mailbox opening it was started under ([`Session::openings`]).
    graph_rx: Option<(Id, bool, bool, u64, Receiver<GraphResult>)>,
    /// The sign-in each job under way was started with: what its answer brings is kept only for
    /// that one ([`job_sign_in`]).
    job_sign_ins: job_sign_in::JobSignIns,
    /// The pieces of a Graph mail run as they come (R3.2), and what they had to say.
    graph_pieces: Option<Receiver<mailcraft_model::sync::GraphMailResult>>,
    graph_problems: Vec<String>,
    /// Pieces of the Graph mail run under way taken in so far: when there were some, the mail
    /// came that way, and the job's own answer has none of it.
    pub(crate) graph_pieces_taken: usize,
    /// One of them held something Microsoft Graph answered with
    /// ([`mailcraft_model::sync::GraphMailResult::answered`]): the sign-in went through (#1556).
    pub(crate) graph_answered: bool,
    /// The account whose Graph mail run follows a sign-in for it that just went through: when
    /// that run is refused too, the owner is told rather than sent to Microsoft's page again (#124).
    graph_after_sign_in: Option<Id>,
    /// Messages of Microsoft accounts being fetched whole ([`graph_fetch`]).
    pub(crate) fetching: graph_fetch::Fetching,
    /// Pages of a search on the server being asked for ([`server_search`]).
    pub(crate) server_searching: server_search::ServerSearching,
    /// Keeping the calendar current between Send/Receive runs ([`calendar_sync`]).
    calendar: calendar_sync::CalendarSync,
    /// Reading an Exchange server account's calendar for the days on screen ([`ews_calendar`]).
    ews_calendar: ews_calendar::EwsCalendar,
    /// The next sign-in for Microsoft Graph also asks for the Favorites' permissions.
    favorites_next: bool,
    /// With `sync_next`: the shared mailbox that is read once the page is answered
    /// ([`shared_mailboxes`], #70).
    shared_next: Option<Id>,
<<<<<<< HEAD
    /// With `shared_next`: that sign-in asks for sending from shared mailboxes too (#70).
    shared_send_next: bool,
    /// With `shared_next`: that sign-in asks for reading the calendars of shared mailboxes too;
    /// without it, for reading the calendars opened by address (#70).
    shared_calendars_next: bool,
    tasks_next: bool,
    /// Proddyt Labs fork: the next sign-in is Google's page for the owner's Google Tasks
    /// ([`task_sync`]).
    google_tasks_next: bool,
    /// Proddyt Labs fork: the refresh tokens for Google Tasks, by account, for the session (the
    /// system's credential store keeps them when the owner lets it). Never mail's.
    pub(crate) google_tasks_refresh: std::collections::HashMap<Id, String>,
    /// The next sign-in asks for changing the automatic replies ([`auto_replies`]).
    replies_next: bool,
    pub(crate) tasks: task_sync::TaskSync,
    /// Proddyt Labs fork: the Google Keep jobs and what they said ([`keep_sync`]).
    pub(crate) gkeep: keep_sync::KeepSync,
    /// The Google Keep master token of each connected account, for this session (also in the
    /// system's credential store when the owner lets it). Never shown: a `Secret`.
    pub(crate) gkeep_master: std::collections::HashMap<Id, mailcraft_model::keep::Secret>,
    /// The Notes module's selection and what is typed in its editor ([`notes_view`]).
    pub(crate) notes_ui: notes_view::NotesUi,
    rules_next: bool,
=======
    /// The next sign-in is the one page for an older sign-in ([`server_sync`]).
    sync_next: bool,
    /// The accounts whose one question about that is on screen or on Microsoft's page, and those
    /// whose question went away unanswered in this session (not put again by itself).
    pub(crate) sync_asking: std::collections::HashSet<Id>,
    pub(crate) sync_declined: std::collections::HashSet<Id>,
    /// The IMAP accounts whose question about their categories was put in this run, and the mailbox
    /// as it was when none was to be put ([`categories_on_server`]).
    pub(crate) categories_put_off: std::collections::HashSet<Id>,
    pub(crate) categories_looked: Option<(u64, u64)>,
    /// The personal Microsoft accounts whose mail waits to go over SMTP for the owner's permission
    /// (#2603, [`smtp_permission`]).
    pub(crate) smtp_send_waits: std::collections::HashSet<Id>,
    /// The accounts whose page was answered with the shared mailboxes' permissions in this session:
    /// a job that still finds them missing doesn't open it again by itself.
    pub(crate) shared_page_given: std::collections::HashSet<Id>,
    /// Why mail waiting in one of an account's shared mailboxes was held when its page was
    /// refused: File › Info keeps saying so, with Ask again, until the owner allows it.
    pub(crate) shared_send_refused: std::collections::HashMap<Id, String>,
    pub(crate) tasks: task_sync::TaskSync,
>>>>>>> upstream/main
    pub(crate) rules: rule_sync::RuleSync,
    /// The categories' jobs ([`category_sync`]).
    pub(crate) category_sync: category_sync::CategorySync,
    /// The automatic replies' jobs, and what is said of them ([`auto_replies`]).
    pub(crate) auto_replies: auto_replies::AutoRepliesSync,
    /// Opening other people's calendars by address (#70).
    open_shared: open_shared::OpenShared,
<<<<<<< HEAD
    /// Reading the internet calendars that are subscribed to ([`feed_sync`]).
    feeds: feed_sync::FeedSync,
    /// Where each shared mailbox's calendars stand with the owner's permission for them (#70):
    /// what a run found out, and what was asked.
    shared_calendar_perm: std::collections::HashMap<Id, shared_calendars::Permission>,
=======
    /// Subscribed calendars: their addresses and the look under way ([`subscribed`]).
    subscribed: subscribed::Subscribed,
    /// Reading an account's calendars from its CalDAV server ([`dav_job`]).
    dav: dav_job::DavSync,
>>>>>>> upstream/main
    /// The access tokens that read shared mailboxes' calendars (they carry
    /// `Calendars.ReadWrite.Shared`, which a shared mailbox's mail token needn't), in memory only.
    shared_calendar_tokens: std::collections::HashMap<Id, Tokens>,
    /// Shared mailboxes whose server won't let the owner in, and why (no Full Access, no such
    /// mailbox…): shown as No access, and not read again by a Send/Receive that started by
    /// itself, only by one the owner asks for (#70).
    shared_refused: std::collections::HashMap<Id, mailcraft_model::sync::SharedRefusal>,
    /// The online archives read this session, each with the folder of its that was on screen at
    /// the last read (0: none): an archive is read when it is first opened, and again each time
    /// one of its folders comes on screen (#1818).
    archive_reads: std::collections::HashMap<Id, Id>,
    /// The online archives whose last read failed: not read again by themselves (no read at every
    /// frame) until the owner asks (Refresh, Send/Receive), and the folder pane says so (#1818).
    archive_failed: std::collections::HashSet<Id>,
    /// Shared mailboxes just added in Add Shared Mailbox whose Inbox hasn't been read yet: kept
    /// only once it has been, and removed again when it can't be (#70).
    shared_checking: std::collections::HashSet<Id>,
    /// A shared mailbox being added whose first run waits for the Send/Receive under way, which
    /// was called off for it: it starts as soon as that one has stopped.
    shared_check_next: Option<Id>,
    /// The next sign-in asks for mail alone (account setup's "mail only").
    mail_only_next: bool,
    /// A sign-in the host is waiting on (the owner is in the browser).
    signing_in: Option<SigningIn>,
    /// Revocations at Google under way for accounts removed ([`google_revoke`]).
    revoking: Vec<google_revoke::Revoking>,
    /// Sign-ins called off because their Google account was removed: what they still bring is
    /// revoked, never adopted ([`google_revoke`]).
    revoking_sign_ins: Vec<google_revoke::CalledOff>,
    /// A sign-in could not be revoked at Google: the message box that says so is owed.
    google_not_revoked: bool,
    /// Removed accounts' Microsoft sign-ins, which Microsoft keeps: the lines that offer their
    /// page are owed, first one first ([`microsoft_removed`], #2633).
    microsoft_removed: Vec<microsoft_removed::MicrosoftRemoved>,
    /// Every sign-in of a removed Microsoft account being ended, on the owner's yes.
    ending_sessions: Option<microsoft_removed::Ending>,
    /// The application and kind of account each account's last sign-in in this window went
    /// through (ids, not secrets): whose grant its tokens are ([`microsoft_removed`]).
    signed_in_grant: std::collections::HashMap<Id, microsoft_removed::Grant>,
    /// The application the sign-in for an account being set up went through.
    setup_client: Option<String>,
    /// How long each Encrypted message has been on screen, as (since, last seen) in milliseconds
    /// and the frame it was last seen in: one is opened only after it has stayed (#30 part 6).
    decrypt_dwell: std::collections::HashMap<Id, (f64, f64, u64)>,
    /// Messages the owner chose with input of their own (a click or key on a row, the Open
    /// button, a window they opened), with the bytes each had then: an Encrypted message is
    /// opened only if it is one of these, with the same bytes. Nothing the control channel or an
    /// agent does adds to it (see `MailApp::owner_picks`).
    owner_chose: Vec<(Id, mailcraft_engine::decrypt::Basis)>,
    /// Frames the window has begun; the frame the control channel last did something in.
    epoch: u64,
    control_epoch: Option<u64>,
    /// The frame an opened message's text was last drawn in.
    decrypted_drawn: Option<u64>,
    /// How many opened messages the engine had let go of when the layout cache was last cleaned.
    decryption_gen: u64,
    /// Encrypted messages the host is opening, by message, with the job's token (#30 part 6).
    /// Never saved.
    decrypting:
        std::collections::HashMap<Id, (u64, std::sync::mpsc::Receiver<Result<mailcraft_engine::decrypt::Plain, mailcraft_engine::decrypt::Failure>>)>,
    /// Large messages' Digital signatures being checked ([`signature_checks`]). Never saved.
    signature_checks: signature_checks::Running,
    /// What a sign-in for an account that is being set up came to, until its dialog takes it.
    setup_sign_in: Option<Result<Tokens, String>>,
    /// An administrator's approval the host is waiting on, and what the last came to ([`approval`]).
    approvals: approval::Approvals,
    /// A synchronisation in flight: an IMAP run, or a JMAP account's ([`MailRun`]).
    sync_rx: Option<MailRun>,
    /// What the run in flight has come to so far, piece by piece.
    sync_totals: mailcraft_engine::cmd::account::SyncTotals,
    /// The run in flight: whose it is, how much was still waiting to go out when it turned to
    /// bringing mail down (unknown until then), whether it was called off to let more out, and
    /// whether nobody asked for it (it comes back as it was).
    sync_run: Option<(Id, Option<usize>, bool, bool)>,
    /// The runs of Exchange server accounts beside the run in flight ([`ews_push_lane`]), and when
    /// the accounts were last looked at for what waits to go and the runs for what was done meanwhile.
    ews_extra: Vec<ews_push_lane::ExtraRun>,
    /// How long a frame takes in Exchange pieces ([`ews_mail::EwsFrame`]), and whether the last
    /// frame left some waiting, so that the window looks again at once.
    ews_frame_budget: std::time::Duration,
    ews_more: bool,
    /// The frames that took pieces in: it says whether the first Exchange run or those beside it
    /// go first.
    ews_turn: usize,
    ews_push_checked: f64,
    ews_extra_checked: f64,
    /// A piece of the run in flight said the server refused the sign-in.
    sync_refused: bool,
    /// The accounts whose access token a server refused during a run, renewed and tried once more
    /// in the same Send/Receive: a second refusal waits for the next one, never a third try. Each
    /// account's own: another account's renewal neither replaces nor ends it (#1844 review).
    token_retried: std::collections::HashSet<Id>,
    /// Who the account of the run in flight signed in as when it started
    /// ([`mailcraft_engine::cmd::account::signer`]): what the run finds of its sign-in counts only
    /// while the account still signs in as that (#1556).
    sync_signer: Option<String>,
    /// The same for the Graph job in flight (`graph_rx`): its account's, or a shared mailbox's
    /// owner's.
    graph_signer: Option<String>,
    /// Something went wrong in some piece of the Exchange server run under way (an error, a folder
    /// it couldn't read, a piece refused): an online archive's run is judged by the whole run,
    /// never by its last piece alone (#1834 review).
    ews_run_trouble: bool,
    /// What the Exchange server run under way told the owner went wrong, each line once (#1834
    /// review, #3303).
    ews_run_said: Vec<String>,
    /// What a run that was to read only some (it only went up, or read one folder) told the owner
    /// went wrong, by account: the whole run after it says it again, so that it isn't taken away
    /// before it could be read (#3303). Kept in memory only.
    ews_carried: std::collections::HashMap<Id, Vec<String>>,
    /// The Exchange run under way only goes up, or reads the Inbox and the folder on screen because
    /// its server said there is new mail: called off to go up first, it starts again as the same
    /// kind of run, not a whole one (#2594).
    ews_run_marks: (bool, bool),
    /// The round's marks the Exchange run under way took when it was handed over (only goes up,
    /// light), whether or not it went by them: a run of every folder while a change to the calendar
    /// or the contacts waits to go up takes them too, and they go back as they were if it never
    /// goes (#3027 review).
    ews_run_took: (bool, bool),
    /// Whether the Exchange server run under way reads every folder, and so the folder on screen
    /// next ([`ews_folder_look`]); a light run, an Inbox pass or a run that only goes up does not.
    ews_run_follows: bool,
    /// Some piece of that run said it was stopped: judged with what stopped it at the run's end.
    ews_run_stopped: bool,
    /// The password the run in flight (IMAP, JMAP or Exchange) went with, to its end: what the
    /// system is asked to remember once a run (#802), and what a refusal is about (#1556).
    sync_password: Option<mailcraft_model::secret::Secret>,
    /// Whether the system was asked to remember it already, or isn't to be ([`Self::keep_accepted_password`]).
    sync_password_kept: bool,
    /// The outgoing server's own password that run went with, kept like [`Self::sync_password`],
    /// with the credential key it was for (#1089): its verdict is for that sign-in only.
    sync_outgoing_password: Option<(String, mailcraft_model::secret::Secret)>,
    /// Whether the run under way is a quiet one that left the Outbox's mail out for want of the
    /// outgoing server's own password: said among the account's problems when it ends (#1089).
    sync_outbox_left: bool,
    /// JMAP accounts whose server turned their credential down this session: no round that starts
    /// by itself goes back to one until the owner asks for its Send/Receive ([`jmap_mail`]).
    jmap_refused: std::collections::HashSet<Id>,
    /// Exchange server accounts whose server turned their password down (#971), apart from
    /// `jmap_refused`, which a run that stopped at a certificate is put in too: only these are
    /// said to be turned down ([`MailApp::ews_turned_down`]). Cleared with `jmap_refused`.
    ews_refused: std::collections::HashSet<Id>,
    control_rx: Option<Receiver<ControlRequest>>,
    shot_token: u64,
    queued_shots: Vec<(u64, f64, u32)>,
    /// Frames the integration handed back, by the token they were asked with.
    shot_images: std::sync::Arc<std::sync::Mutex<Vec<(u64, std::sync::Arc<egui::ColorImage>)>>>,
    /// Screenshots waiting for their picture: (token, path, inline, reply, deadline, and for an
    /// agent's the frame it was asked in). The agent's mark is part of the entry, so it can't be
    /// lost while the shot waits.
    pending_shots: Vec<(u64, Option<String>, bool, std::sync::mpsc::Sender<Value>, f64, Option<u64>)>,
    pub(crate) synthetic: Vec<egui::Event>,
    /// What the Edit menu of the macOS menu bar was chosen for (its ⌘X, ⌘C, ⌘V…), as the input a
    /// text field takes, for the window that has the keyboard: the main one, or a message or an
    /// appointment in a window of its own (#1500). Not the control channel's ([`Self::synthetic`]).
    pub(crate) edit_keys: Vec<egui::Event>,
    /// [`Self::edit_keys`] waited a whole frame for a window with the keyboard: the next one drops them.
    edit_keys_waited: bool,
    /// What agents want that waits for the owner's yes ([`agent_gate`]).
    pub(crate) asking: agent_gate::Questions,
    styled: bool,
    /// The interface theme last installed in egui ([`theme::apply`]).
    applied_theme: Option<(egui::ThemePreference, theme::ThemeChoice)>,
    /// Whether animations play, and the system's answer as last asked ([`motion`], #1183).
    motion: motion::Tracker,
    /// The interface language last told the host ([`Services::on_language`]).
    applied_language: Option<i18n::Lang>,
    fonts_frames: u32,
    pub frame_ms: f64,
    /// When the last run of the logic began ([`now_ms`]).
    pub(crate) logic_began: f64,
    /// When the window last had a field for a secret ([`agent_gate::begin`]).
    pub(crate) secret_at: f64,
    /// An agent's input is in [`Self::synthetic`].
    pub(crate) agents_input: bool,
    /// The opening of a dialog ([`windows::Windows::dialog_gen`]) that the owner's own hand brought up.
    pub(crate) question_by_hand: Option<u64>,
    /// How long a question of the window's own has been on the screen, and which opening it was.
    pub(crate) question_seen: (u64, agent_gate::OnScreen),
    /// The question of the window's own that an agent brought up.
    pub(crate) brought: agent_gate::Brought,
    /// The owner's mouse pressed Send for the command that runs next ([`agent_gate::send_pressed`]).
    pub(crate) send_clicked: bool,
    /// The command that runs next is the owner's yes to a question.
    pub(crate) send_answer: bool,
    /// The message an agent wrote or changed that the owner said yes to sending, as it was asked about.
    pub(crate) send_yes: Option<Box<mailcraft_engine::Compose>>,
    /// The first close to the tray is being explained ([`close_to_tray`]).
    pub(crate) tray_asks: bool,
    /// What the owner said no to an agent about, by kind.
    pub(crate) said_no: agent_gate::SaidNo,
    /// The last frame that had a page on it an agent is given no picture of ([`agent_pages`]).
    pub(crate) unlisted_drawn: Option<u64>,
    /// The window title last sent; a viewport command schedules a repaint, so only send changes.
    sent_title: String,
    pub quit_requested: bool,
    /// The host hid the main window (put away in the tray, say): it is out of sight as a
    /// minimised one is ([`out_of_sight::window_out_of_sight`]).
    pub window_hidden: bool,
    /// The host has the main window hidden in the tray, as it was when this frame began, and
    /// until it is back with the keyboard: on Windows and X11 the system reports such a window
    /// neither minimized nor covered, yet a pass of it may run outside the toolkit's event loop,
    /// where no window of the system can be made, so those wait ([`windows`], #2767). Apart from
    /// [`MailApp::window_hidden`], which would also start letting go of memory
    /// ([`out_of_sight`]).
    pub in_tray: bool,
    /// A window the owner opened (not one an agent opened) is waiting for the main window to come
    /// back from the tray: the host brings it back and clears this.
    pub wants_main: bool,
    /// MailCraft's data was removed from this computer ([`data_removal`]): nothing is written
    /// or remembered from here on, and the window goes when its report is read.
    pub data_removed: bool,
    /// The files are being removed on a thread of its own ([`data_removal::Removal`]): the window
    /// shows how far it has got and doesn't close until it is done.
    pub(crate) data_removal: Option<data_removal::Removal>,
    /// The mailbox's encryption being turned on or off, or its recovery key asked for.
    pub(crate) mailbox_encryption: mailbox_encryption::State,
    /// Save the mailbox by itself a moment after each change (on by default).
    pub autosave: bool,
    /// Open account setup when the app starts on a mailbox nobody has set up yet (the host turns
    /// this on for an ordinary start; not for the sample or a mailbox named on the command line).
    pub offer_setup: bool,
    /// Offer each Microsoft account still on IMAP the switch to Microsoft Graph, on its page, by
    /// itself ([`graph_switch`]): the desktop app does, for a mailbox kept in a file. Off, the
    /// page opens only when asked for (`ui.graphSwitch`).
    pub offer_graph_switch: bool,
    /// Microsoft accounts on IMAP whose page offering the switch to Microsoft Graph was shown
    /// in this run (closed without an answer, it is shown again in the next one).
    graph_switch_shown: std::collections::HashSet<Id>,
    /// Accounts switching to Microsoft Graph for which the switch was tried since their last
    /// Send/Receive ([`graph_switch`]).
    graph_switch_tried: std::collections::HashSet<Id>,
    /// The copy of the mailbox being written before an account switches to Microsoft Graph
    /// ([`graph_switch`]): the window shows that it is working until it is done.
    pub(crate) graph_switch_copy: Option<graph_switch::Copying>,
    /// Accounts for whose switch a copy was written that the mailbox changed under: where it is (the
    /// next is written over it), and how many in a row were.
    graph_switch_outdated: std::collections::HashMap<Id, (std::path::PathBuf, u8)>,
    /// Accounts whose waiting switch was offered "Switch without Them" in this run.
    graph_switch_waiting_shown: std::collections::HashSet<Id>,
    /// Why switches failed, each for a message box that waits until nothing else asks the owner
    /// anything ([`graph_switch`]).
    graph_switch_failures: Vec<String>,
    /// Accounts whose failed switch opens no message box: a command asked for it, or the owner had
    /// the box and it was tried again by itself.
    graph_switch_quiet: std::collections::HashSet<Id>,
    /// Scroll bars float over what they scroll, slim, and show only while it moves or the pointer
    /// is over it, as a Mac's do: the message list keeps no lane for its bar and has no arrows.
    /// On a Mac only; tests and screenshots turn it on anywhere.
    pub overlay_scroll_bars: bool,
    /// The window is drawn for headless screenshots (`examples/ui_shot`): a password shown with
    /// its eye is drawn as dots all the same, as while `ui.screenshot` waits for a frame (#438).
    pub headless_shots: bool,
    /// This frame's input came from the control channel (`synthetic`), or a request from it is
    /// being handled: a password's eye doesn't answer it (#438), and what it selects in a message
    /// isn't put in the primary selection (`reading::select::settle`, `compose::editor`).
    driven: bool,
    /// The command waiting for its message to download was asked while [`Self::driven`]: it runs
    /// driven too, so what it opens is the control channel's ([`graph_fetch`], #2767).
    fetch_driven: bool,
    /// An agent's input asked for it. (Its commands don't wait: they are refused.)
    fetch_agents: bool,
    /// The account whose Inbox pass is under way.
    inbox_run: Option<Id>,
    /// The Inbox checked by itself every minute, between rounds (#276, [`inbox_pass`]).
    inbox_check: inbox_pass::InboxCheck,
    /// The folder on screen of an Exchange server account, read by itself ([`ews_folder_look`]).
    folder_look: ews_folder_look::FolderLook,
    /// The server id of the folder on screen, shared with the Exchange runs under way, which read
    /// it next ([`ews_mail::EwsJob::on_screen`]).
    ews_on_screen: std::sync::Arc<std::sync::Mutex<String>>,
    /// The Inboxes listened to for new mail (#276, [`idle_watch`]).
    idle: idle_watch::IdleWatches,
    /// When snoozed mail last had its Return times looked at ([`snooze_tick`]), in seconds.
    snooze_last: i64,
    /// When follow-up reminders were last settled ([`follow_up_tick`]), in seconds.
    follow_up_last: i64,
    /// JMAP accounts the owner pressed Send in while their secret wasn't at hand: each is asked
    /// for it once, when nothing else is under way ([`MailApp::ask_for_jmap_send`]).
    jmap_send_asks: std::collections::HashSet<Id>,
    /// An Exchange server account whose server turned down the password a Send/Receive the owner
    /// asked for went with, while another question was open (Add Account's last page, say): its
    /// password is asked for as soon as nothing else is under way ([`ews_mail`], #971).
    ews_ask_again: Option<Id>,
    /// The account whose mail server turned away the Send/Receive the owner asked for without
    /// saying the password is wrong: it is asked for as soon as nothing else is under way (#2804).
    password_ask_again: Option<std::collections::VecDeque<Id>>,
    /// How many changes the server made in the JMAP run under way, as its pieces said so far.
    jmap_made: usize,
    last_autosave: f64,
    /// It was said that removed mail is still in the mailbox file ([`mailcraft_engine::store::removed_mail_stays`]).
    #[cfg(not(target_arch = "wasm32"))]
    stays_said: bool,
    /// What was last said of the browser's storage not taking the mailbox (`autosave`).
    unkept_said: Option<opening::StoredState>,
    /// The mailbox kept in the browser as it was downloaded last: a replace writes only over that.
    stored_copy: Option<Vec<u8>>,
    /// The File › New or File › Open under way passed the copy's check
    /// ([`opening::copy_still_stored`]).
    swap_copied: Option<Vec<u8>>,
    /// When the messages being written were last saved by themselves, by the session's clock
    /// (seconds; `None`: none has had changes since one was opened).
    draft_saved_at: Option<i64>,
    /// The messages whose background save came due and waits for the owner's own key to be looked up.
    drafts_waiting: Vec<u64>,
    saved_rev: u64,
    /// How far the background saver has got with what it was handed, as of this frame (`None`:
    /// nothing waiting or being written).
    pub(crate) save_progress: Option<mailcraft_engine::io::SaveProgress>,
    /// The window was asked to close while a save was still to be written: the state it was
    /// asked to close with (the session's `rev`), which closes it once written
    /// ([`MailApp::close_requested`]). A download that goes on meanwhile changes the mailbox
    /// every page: those later states are `save_on_exit`'s.
    pub(crate) closing_after_save: Option<u64>,
    /// What closing waited for is written: the next close request goes through.
    close_ready: bool,
    /// What closing waited for couldn't be written (the status bar said why): the window stayed
    /// open, and the next close request goes through without waiting again, until a save works.
    close_anyway: bool,
    /// The signature open in File › Signatures that couldn't be kept when the window was closed
    /// (#1746) or its page left (#1652): the page stayed, or came back, saying why, and the same
    /// again lets its changes go, unless there are more by then.
    pub(crate) signature_held: Option<SignatureHeld>,
    /// The window is going away ([`leaving`]): no Send/Receive starts any more.
    leaving: bool,
    /// The accounts whose last run left with changes for the server, and the step to undo or redo
    /// ([`Session::undo_steps_moved`]) that was the last one then.
    left_with_changes: std::collections::BTreeMap<Id, u64>,
    /// File › New or File › Open, asked for while the saver had the open mailbox to write: it
    /// runs once the saver is done with the file ([`MailApp::through_saver`]).
    pub(crate) after_save: Option<(String, Value)>,
    /// The Calendar's Copy, Cut or Paste chosen in Command Search, and how many more passes it
    /// waits for the search window to be gone ([`calendar_view::after_search`]).
    pub(crate) after_search: Option<(String, u8)>,
    /// Whether the selected calendar items read as a set to copy, as of the mailbox's revision and
    /// the selection it was worked out for: the ribbon asks every frame.
    pub(crate) copy_hint: calendar_view::CopyHint,
    /// What became of the last command that waited for a save (`ui.inspect`'s `saving.last`): an
    /// agent that was answered `"pending": "save"` learns here whether it ran.
    pub(crate) after_save_outcome: Option<Value>,
    /// The command that waited for a save is running now: it isn't deferred again.
    running_after_save: bool,
    /// The egui context, once the first frame has run (background work wakes the UI with it).
    pub(crate) ctx: Option<egui::Context>,
    /// The file dialog the host is showing, and what its answer is for ([`files`]).
    pub(crate) file_dialog: Option<files::PendingDialog>,
    /// Calendar and contact files the system asked MailCraft to open, each waiting to be asked
    /// about ([`files::ask_next`]).
    pub(crate) opened_waiting: std::collections::VecDeque<String>,
    /// The time zone the calendar was shown in when the window was last laid out: what the
    /// appointments that stand open were read by ([`MailApp::follow_zone`]).
    shown_zone: Option<mailcraft_time::Zone>,
    /// Where each calendar occurrence was drawn (for clicks injected by tests and agents).
    pub(crate) hit: control::HitMap,
    /// The reminders window: what is due, what was put off.
    pub(crate) reminders: reminders::State,
    /// What went wrong in each account's last Send/Receive, until a run of it goes through:
    /// the account, its name, when, and the lines, as texts said in the interface's language
    /// when they are shown (#872).
    sync_problems: Vec<(Id, String, String, Vec<mailcraft_i18n::Text>)>,
    /// What the window has said of documents the computer refused to remove (#2816).
    refused_docs: RefusedReport,
    /// The problem texts the log has had from each account's last run (`problem_log`).
    logged_problems: problem_log::ProblemLog,
    /// Send/Receive Progress, when it is open ([`sync_panel`]).
    pub(crate) sync_panel: Option<sync_panel::Panel>,
    /// What runs now was asked for by the owner's own hand: a frame of the window that a press, a
    /// release or a key started, or a file let go over it (#152). Never so for the control
    /// channel, an agent or the background.
    pub(crate) by_hand: bool,
    /// The engine's last refusal as it was ([`execute`](Self::execute)), so that the window says
    /// it in the interface language; scripts and agents get its English.
    last_error: Option<mailcraft_engine::CmdError>,
    /// A refusal of what the owner has just done by hand, shown in a message box once the frame
    /// is laid out ([`MailApp::refusal`]).
    pub(crate) refused: Option<String>,
    /// Messages and appointments opened in windows of their own ([`windows`]).
    pub(crate) windows: windows::Windows,
    /// Pictures from the web: which messages may show them, and the ones on their way.
    pub(crate) remote_pictures: reading::RemotePictures,
    /// A print job on its way to the printer ([`printing::tick`] says how it went).
    pub(crate) print_job: Option<printing::Sending>,
    /// The one-click unsubscribe on its way, and what came of the last one (#1207).
    pub(crate) unsubscribing: reading::unsubscribe::Unsubscribing,
    /// The pictures of the senders in the message list, as far as they have come.
    pub(crate) sender_images: sender_images::SenderImages,
    /// Contacts' own pictures, decoded ([`contact_pictures`]).
    pub(crate) contact_pictures: contact_pictures::ContactPictures,
    /// Letting go of memory while the main window is out of sight ([`out_of_sight`]).
    pub(crate) out_of_sight: out_of_sight::OutOfSight,
    /// The text selected in the messages that are being read, in the pane and in windows.
    pub(crate) text_selection: reading::Selections,
    /// The last calendar command the owner ran to its end ([`MailApp::run`]), numbered, with how
    /// it went: an appointment window whose save had to ask first learns from it what came of
    /// the question once it is answered.
    pub(crate) ran: (u64, String, Result<Value, String>),
    /// When people are free and busy, as Find a Time found out ([`scheduling`]).
    pub(crate) free_busy: scheduling::Store,
    /// Names of the message being written looked up in an address list ([`check_names`]).
    pub(crate) resolving: Option<check_names::Resolving>,
    /// People's Address Book while it is shown: who the search found, kept nowhere else (#1262).
    pub(crate) address_book: Option<address_book::AddressBook>,
    /// The whole address lists of Exchange server accounts, downloaded from their Offline Address
    /// Books for People's Address Book: in memory while the program runs, never written (#1393).
    pub(crate) address_lists: Vec<address_book::HeldList>,
    /// The Exchange server accounts whose server the owner asked to say again what else their
    /// mailbox takes mail at (`ui.readOrganisation`): their address list is downloaded at once.
    pub(crate) organisation_asked: Vec<address_book::OrganisationAsk>,
    /// What this run knows of new versions ([`updates`]).
    pub(crate) updates: updates::Updates,
    /// The desktop alerts shown, and the mailbox as the last Send/Receive found it ([`alerts`]).
    pub(crate) alerts: alerts::State,
    /// The mailbox the window starts with is still being read ([`opening`]).
    pub(crate) opening: Option<opening::Opening>,
    /// What the window takes up once it shows its mailbox ([`opening::after`]).
    pub(crate) later: opening::Later,
    /// Another mailbox being read in the background, to take the place of this one ([`opening`]).
    pub(crate) reading_ahead: Option<opening::ReadAhead>,
    /// `file.open` runs for a mailbox read in the background: it isn't read again.
    pub(crate) swapping: bool,
    /// A Send/Receive that waits for the "sending" marks of what it sends to be written to the
    /// mailbox file before it is handed to the host ([`sending`], AU3-26).
    pub(crate) send_gate: Option<sending::Waiting>,
}

/// A Send/Receive of one account in flight, its pieces to come. A JMAP account's run takes the place
/// of an IMAP one, so that whatever waits for a Send/Receive (another run, Cancel, Skip, a round by
/// itself, the calendar's job) waits for it too.
pub(crate) enum MailRun {
    /// An IMAP account's run: the account, and the mailbox opening it was started under.
    Imap { account: Id, opening: u64, rx: Receiver<SyncResult> },
    /// `opening`: the mailbox opening it was started under ([`Session::openings`]).
    Jmap { account: Id, opening: u64, pieces: Receiver<mailcraft_model::sync::JmapMailResult> },
    /// An Exchange server account's run ([`ews_mail`]).
    Ews { account: Id, opening: u64, pieces: Receiver<mailcraft_model::sync::EwsMailResult> },
}

impl MailApp {
    pub fn new(session: Session, services: Services) -> Self {
        let saved_rev = session.rev();
        let own_mailbox = session.path.as_ref().map(|p| unconfirmed::kept_path(&p.to_string_lossy()));
        MailApp {
            session,
            trust_anchors_arriving: None,
            gifs_arriving: Vec::new(),
            row_checks_left: 1,
            row_checks_wanted: false,
            security: security::State::default(),
            encryption_shown: None,
            ui: UiState::default(),
            spelling_ignored: Default::default(),
            spelling_rev: 0,
            attachment_selection: None,
            attachment_preview: None,
            attached_files: None,
            attached_names: Default::default(),
            pending_attachment_preview: None,
            read_wait: None,
            services,
            dialog: None,
            dialog_next: None,
            people_picked: Vec::new(),
            status_msg: None,
            integrated_titlebar: false,
            search_text: String::new(),
            search_focus: false,
            advanced_search: None,
            advanced_search_held: None,
            search_box_shown: false,
            quote_auto_edited: Default::default(),
            quote_owner_opened: Default::default(),
            quote_agent_started: Default::default(),
            quote_agent_drafts: Default::default(),
            body_focus_wanted: None,
            recipient_focus_wanted: None,
            signature_focus_wanted: false,
            signatures_shown: false,
            date_format_draft: None,
            signature_note: None,
            signature_file_preview: None,
            signature_file_history: Default::default(),
            signature_rename: None,
            input_trail: std::collections::VecDeque::new(),
            reveal_selection: false,
            reveal_centered: false,
            drawn: None,
            listed_count: None,
            list_page_rows: 10,
            passwords: Default::default(),
            outgoing_passwords: Default::default(),
            older_passwords: Default::default(),
            dav_passwords: Default::default(),
            dav_forgetting: Vec::new(),
            dav_forget_queue: Vec::new(),
            dav_forget_refused: Default::default(),
            ews_unreadable: Default::default(),
            ews_signed_in: Default::default(),
            ews_certificate: Default::default(),
            secrets_opening: 0,
            secret_cache: Default::default(),
            client_secrets: Default::default(),
            secret_read: None,
            secrets_asked: None,
            seal_settings: false,
            settings_seal: Default::default(),
            secrets_noted: Vec::new(),
            read_forgotten: Default::default(),
            sync_after_secrets: Vec::new(),
            unconfirmed: false,
            kept_unconfirmed: false,
            held_changes: None,
            shared_address_judged: None,
            sign_in_troubles_said: None,
            settings_unread: None,
            software_drawing: false,
            held: Default::default(),
            own_mailbox,
            secrets_trouble: None,
            tokens: Default::default(),
            graph_tokens: Default::default(),
            graph_rx: None,
            job_sign_ins: Default::default(),
            graph_pieces: None,
            graph_problems: Vec::new(),
            graph_pieces_taken: 0,
            graph_answered: false,
            graph_after_sign_in: None,
            fetching: Default::default(),
            server_searching: Default::default(),
            calendar: Default::default(),
            ews_calendar: Default::default(),
            favorites_next: false,
            shared_next: None,
<<<<<<< HEAD
            shared_send_next: false,
            shared_calendars_next: false,
            tasks_next: false,
            google_tasks_next: false,
            google_tasks_refresh: Default::default(),
            rules_next: false,
            replies_next: false,
=======
            sync_next: false,
            sync_asking: Default::default(),
            sync_declined: Default::default(),
            categories_put_off: Default::default(),
            categories_looked: None,
            smtp_send_waits: Default::default(),
            shared_page_given: Default::default(),
            shared_send_refused: Default::default(),
>>>>>>> upstream/main
            tasks: Default::default(),
            gkeep: Default::default(),
            gkeep_master: Default::default(),
            notes_ui: Default::default(),
            rules: Default::default(),
            category_sync: Default::default(),
            auto_replies: Default::default(),
            open_shared: Default::default(),
<<<<<<< HEAD
            feeds: Default::default(),
            shared_calendar_perm: Default::default(),
=======
            subscribed: Default::default(),
            dav: Default::default(),
>>>>>>> upstream/main
            shared_calendar_tokens: Default::default(),
            shared_refused: Default::default(),
            archive_reads: Default::default(),
            archive_failed: Default::default(),
            shared_checking: Default::default(),
            shared_check_next: None,
            mail_only_next: false,
            signing_in: None,
            revoking: Vec::new(),
            revoking_sign_ins: Vec::new(),
            google_not_revoked: false,
            microsoft_removed: Vec::new(),
            ending_sessions: None,
            signed_in_grant: Default::default(),
            setup_client: None,
            decrypting: Default::default(),
            signature_checks: Default::default(),
            decrypt_dwell: Default::default(),
            owner_chose: Vec::new(),
            epoch: 0,
            control_epoch: None,
            decrypted_drawn: None,
            decryption_gen: 0,
            setup_sign_in: None,
            approvals: Default::default(),
            sync_rx: None,
            sync_totals: Default::default(),
            sync_run: None,
            ews_extra: Vec::new(),
            ews_frame_budget: SYNC_FRAME_BUDGET,
            ews_more: false,
            ews_turn: 0,
            ews_push_checked: 0.0,
            ews_extra_checked: 0.0,
            sync_refused: false,
            token_retried: Default::default(),
            sync_signer: None,
            graph_signer: None,
            ews_run_trouble: false,
            ews_run_said: Vec::new(),
            ews_carried: std::collections::HashMap::new(),
            ews_run_follows: false,
            ews_run_marks: (false, false),
            ews_run_took: (false, false),
            ews_run_stopped: false,
            sync_password: None,
            sync_password_kept: false,
            sync_outgoing_password: None,
            sync_outbox_left: false,
            jmap_refused: Default::default(),
            ews_refused: Default::default(),
            control_rx: None,
            shot_token: 0,
            queued_shots: Vec::new(),
            shot_images: Default::default(),
            pending_shots: Vec::new(),
            synthetic: Vec::new(),
            edit_keys: Vec::new(),
            edit_keys_waited: false,
            asking: Default::default(),
            styled: false,
            applied_theme: None,
            motion: motion::Tracker::default(),
            applied_language: None,
            fonts_frames: 0,
            frame_ms: 0.0,
            logic_began: now_ms(),
            unlisted_drawn: None,
            secret_at: f64::NEG_INFINITY,
            agents_input: false,
            question_by_hand: None,
            question_seen: Default::default(),
            brought: Default::default(),
            send_clicked: false,
            send_answer: false,
            send_yes: None,
            tray_asks: false,
            said_no: Default::default(),
            sent_title: String::new(),
            shown_zone: None,
            quit_requested: false,
            window_hidden: false,
            in_tray: false,
            wants_main: false,
            data_removed: false,
            data_removal: None,
            mailbox_encryption: Default::default(),
            autosave: true,
            offer_setup: false,
            offer_graph_switch: false,
            graph_switch_shown: Default::default(),
            graph_switch_tried: Default::default(),
            graph_switch_copy: None,
            graph_switch_outdated: Default::default(),
            graph_switch_waiting_shown: Default::default(),
            graph_switch_failures: Vec::new(),
            graph_switch_quiet: Default::default(),
            overlay_scroll_bars: cfg!(target_os = "macos"),
            headless_shots: false,
            driven: false,
            fetch_driven: false,
            fetch_agents: false,
            inbox_run: None,
            inbox_check: Default::default(),
            folder_look: Default::default(),
            ews_on_screen: Default::default(),
            idle: Default::default(),
            snooze_last: 0,
            follow_up_last: 0,
            jmap_send_asks: Default::default(),
            ews_ask_again: None,
            password_ask_again: None,
            jmap_made: 0,
            last_autosave: 0.0,
            #[cfg(not(target_arch = "wasm32"))]
            stays_said: false,
            unkept_said: None,
            stored_copy: None,
            swap_copied: None,
            draft_saved_at: None,
            drafts_waiting: Vec::new(),
            saved_rev,
            save_progress: None,
            closing_after_save: None,
            close_ready: false,
            close_anyway: false,
            signature_held: None,
            leaving: false,
            left_with_changes: Default::default(),
            after_save: None,
            after_search: None,
            copy_hint: calendar_view::CopyHint::default(),
            after_save_outcome: None,
            running_after_save: false,
            ctx: None,
            file_dialog: None,
            opened_waiting: Default::default(),
            hit: Default::default(),
            reminders: Default::default(),
            sync_problems: Vec::new(),
            refused_docs: RefusedReport::default(),
            logged_problems: Default::default(),
            sync_panel: None,
            by_hand: false,
            last_error: None,
            refused: None,
            windows: Default::default(),
            remote_pictures: Default::default(),
            print_job: None,
            unsubscribing: Default::default(),
            sender_images: Default::default(),
            contact_pictures: Default::default(),
            out_of_sight: Default::default(),
            text_selection: Default::default(),
            ran: (0, String::new(), Ok(Value::Null)),
            free_busy: Default::default(),
            resolving: None,
            address_book: None,
            address_lists: Vec::new(),
            organisation_asked: Vec::new(),
            updates: Default::default(),
            alerts: Default::default(),
            opening: None,
            later: Default::default(),
            reading_ahead: None,
            swapping: false,
            send_gate: None,
        }
    }

    pub fn with_control(mut self, rx: Receiver<ControlRequest>) -> Self {
        self.control_rx = Some(rx);
        self
    }

    /// The address of the account `choice` names, kept beside its id in `ui.json`.
    fn choice_address(&self, choice: mailcraft_model::AccountChoice) -> String {
        match choice {
            mailcraft_model::AccountChoice::Account(id) => self.session.mailbox.account(id).map(|a| a.email.trim().to_string()).unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// Preferences to save between runs: the UI state plus the engine's preferences and view.
    pub fn prefs(&self) -> UiState {
        let mut ui = self.ui.clone();
        ui.window = ui.window.map(|window| window.scaled(ui.interface_size.zoom_factor().recip()));
        ui.options = self.session.prefs.clone();
        ui.view = self.session.view.clone();
        // All Accounts only while it is what the list shows (#625).
        ui.view.unified = mailcraft_engine::unified::of(&self.session);
        ui.task_account_address = self.choice_address(ui.view.task_account);
        ui.people_account_address = self.choice_address(ui.view.people_account);
        // What is searched for and looked at belongs to the run, not to the next one.
        ui.view.search.clear();
        ui.view.people_search.clear();
        ui
    }

    /// Whether a window of its own is about to open as a window of the system: the host lists the
    /// monitors connected now for it ([`MailApp::set_monitors`]), so that it opens on one (#286).
    pub fn wants_monitors(&self) -> bool {
        self.windows.wants_monitors()
    }

    /// The monitors connected now, in the system's pixels with each one's scale, for the windows
    /// about to open in this frame. An empty list: the system places them.
    pub fn set_monitors(&mut self, monitors: Vec<window_places::Monitor>) {
        self.windows.monitors = Some(monitors);
    }

    /// Start on the window's settings for a new install, for a run that has none saved (no
    /// settings file, one set aside, or a run that keeps none): the engine's preferences become
    /// the ones of [`UiState::default`], which turn on what a session without the window leaves
    /// off (#755). The hosts call this where they would otherwise [`MailApp::apply_prefs`].
    pub fn fresh_prefs(&mut self) {
        self.session.prefs = fresh_options();
    }

    /// Restore preferences saved by [`MailApp::prefs`].
    pub fn apply_prefs(&mut self, ui: UiState) {
        self.ui = UiState { window: ui.restored_window(), ..ui };
        self.ui.backstage = false;
        // As in Outlook, a run starts on Home, and File on Info: where the owner last was isn't
        // where they want to start.
        self.ui.tab = "Home".into();
        self.ui.backstage_page = "info".into();
        self.ui.folder_pane_width = if self.ui.folder_pane_width.is_finite() { self.ui.folder_pane_width.clamp(150.0, 500.0) } else { 230.0 };
        self.ui.list_width = if self.ui.list_width.is_finite() { self.ui.list_width.clamp(240.0, 900.0) } else { 380.0 };
        self.ui.list_height =
            if self.ui.list_height.is_finite() && self.ui.list_height > 0.0 { self.ui.list_height.clamp(120.0, 4000.0) } else { 0.0 };
        (self.ui.sync_panel_width, self.ui.sync_panel_height) = sync_panel::sane_size(self.ui.sync_panel_width, self.ui.sync_panel_height);
        (self.ui.rules_width, self.ui.rules_height) = dialogs::sane_size(self.ui.rules_width, self.ui.rules_height);
        spelling::sanitize_saved(&mut self.ui);
        spelling::bump(self);
        self.ui.collapsed_folders.truncate(10_000);
        self.bound_kept_lists();
        updates::sanitize(&mut self.ui);
        self.ui.options.columns.sanitize();
        self.session.prefs = self.ui.options.clone();
        // Layout choices carry over; the folder, the day and the search start fresh.
        let saved = self.ui.view.clone();
        let v = &mut self.session.view;
        // The module that was open when MailCraft was closed, when the owner chose it (#1400);
        // otherwise the run starts on Mail, as a new session does.
        if self.ui.start_view == start_view::StartView::Last {
            v.module = saved.module;
        }
        (v.sort, v.sort_descending, v.conversations, v.reading_pane, v.folder_pane, v.calendar, v.task_filter) =
            (saved.sort, saved.sort_descending, saved.conversations, saved.reading_pane, saved.folder_pane, saved.calendar, saved.task_filter);
        v.then_by = mailcraft_engine::clean_then_by(v.sort, saved.then_by);
        // How People and Tasks are arranged, likewise.
        v.people_sort = saved.people_sort;
        v.task_sort = saved.task_sort;
        // Proddyt Labs fork: the Tasks board or list, likewise.
        v.task_board = saved.task_board;
        // Gmail's categories as folders or as tabs (#911).
        v.gmail_tabs = saved.gmail_tabs;
        // Where the switch between the modules is (#1174).
        v.nav_foot = saved.nav_foot;
        // One account's tasks and contacts only in the mailbox they were chosen in: in another,
        // the same id is somebody else's account, or none, and the list starts on All accounts.
        let mailbox = &self.session.mailbox;
        v.task_account = restored_choice(mailbox, saved.task_account, &self.ui.task_account_address);
        v.people_account = restored_choice(mailbox, saved.people_account, &self.ui.people_account_address);
        // Which calendars lie over one another is a layout choice too (calendars that this
        // mailbox doesn't have are simply not found).
        (v.overlay, v.overlay_front) = (saved.overlay.iter().copied().take(200).collect(), saved.overlay_front);
        // All Accounts open at quit opens again (#625), where this mailbox still has two mailboxes
        // to put together and a folder of that kind; else the usual folder.
        if let Some(kind) = saved.unified.filter(|k| mailcraft_engine::unified::KINDS.contains(k))
            && mailcraft_engine::unified::offered(mailbox)
            && (self.ui.show_all_accounts || mailcraft_engine::unified::favorites(mailbox).contains(&kind))
            && let Some(anchor) = mailcraft_engine::unified::anchor(mailbox, kind)
        {
            (v.folder, v.unified) = (anchor, Some(kind));
        }
    }

    /// Whether every account's folders of `kind` can be put in view (#625): while the folder pane
    /// lists All Accounts, or that row of it is among the Favorites (#2904), which stays there
    /// with the section hidden (#2359).
    fn all_accounts_opens(&self, kind: mailcraft_model::FolderKind) -> bool {
        self.ui.show_all_accounts || mailcraft_engine::unified::favorites(&self.session.mailbox).contains(&kind)
    }

    /// What a settings file may hold of each list, whoever wrote it.
    fn bound_kept_lists(&mut self) {
        self.ui.recent.truncate(20);
        self.ui.confirmed_mailboxes.truncate(200);
        self.ui.signature_files.retain(|key, value| {
            key.len() <= 8192
                && value.path.len() <= 4096
                && !value.path.contains('\0')
                && (value.path.is_empty() || std::path::Path::new(&value.path).is_absolute())
        });
        if self.ui.signature_files.len() > 200 {
            let mut keys: Vec<String> = self.ui.signature_files.keys().cloned().collect();
            keys.sort();
            keys.truncate(200);
            self.ui.signature_files.retain(|key, _| keys.binary_search(key).is_ok());
        }
        self.ui.collapsed_calendar_groups.truncate(200);
        // What a settings file holds of collapsed groups is cut to what this MailCraft keeps (#929).
        self.ui.options.cap_collapsed();
    }

    /// The sealed part of the settings is back among them ([`private_settings`]), after
    /// [`MailApp::apply_prefs`] went without it: what follows from it.
    fn private_settings_back(&mut self) {
        spelling::sanitize_saved(&mut self.ui);
        spelling::bump(self);
        self.bound_kept_lists();
        self.session.prefs = self.ui.options.clone();
        let mailbox = &self.session.mailbox;
        let kept = &self.ui.view;
        // (Unless the owner has chosen an account since.)
        let v = &mut self.session.view;
        if v.task_account == mailcraft_model::AccountChoice::All {
            v.task_account = restored_choice(mailbox, kept.task_account, &self.ui.task_account_address);
        }
        if v.people_account == mailcraft_model::AccountChoice::All {
            v.people_account = restored_choice(mailbox, kept.people_account, &self.ui.people_account_address);
        }
        if self.unconfirmed {
            self.judge_mailbox();
        }
    }

    /// Whether a command exists and is enabled.
    pub fn enabled(&self, id: &str) -> bool {
        // Nothing runs while the mailbox the window starts with is read, or MailCraft's data is
        // being removed.
        if self.opening.is_some() || self.data_removal.is_some() {
            return false;
        }
        match self.session.registry.get(id) {
            // Cancel All, while the window has a Send/Receive under way.
            Some(_) if id == "sync.cancel" => self.stoppable(),
            // All Accounts, which opens All Inboxes when nothing is said, while it is hidden (#2359).
            Some(_) if id == "view.allAccounts" && !self.all_accounts_opens(mailcraft_model::FolderKind::Inbox) => false,
            // Run Rules Now over the folder in view: greyed where the rules leave the mail alone (a
            // shared mailbox's), as in the folder's menu and the Rules dialog.
            // Empty Folder over every account's Deleted Items (#625): which account's, the window
            // can't say; a folder's own menu names it.
            Some(_) if id == "folder.empty" && mailcraft_engine::unified::of(&self.session).is_some() => false,
            Some(s) if id == "rules.run" => {
                let mb = &self.session.mailbox;
                (s.enabled)(&self.session).is_none() && mb.folder(self.session.view.folder).is_some_and(|f| mb.rules_reach(f.account))
            }
            Some(s) => (s.enabled)(&self.session).is_none(),
            None if id == "ui.sync" => {
                !self.data_removed
                    && self.session.enabled("sync.request")
                    && self.services.can_sync()
                    // (The folder on screen read by itself gives way to it, #2367 review.)
                    && (self.sync_rx.is_none() || self.folder_look_can_give_way())
                    && (self.graph_rx.is_none() || self.inbox_check.under_way())
                    && self.signing_in.is_none()
            }
            None if id == "ui.cancelSignIn" => self.signing_in.is_some() || self.approving(),
            None if id == "ui.cancelSync" => self.sync_rx.is_some() || !self.ews_extra.is_empty() || self.fetching.for_owner(),
            None if id == "ui.cancelOpen" => self.reading_ahead.is_some(),
            None if id == "ui.moreResultsOnServer" => {
                matches!(self.server_link(), server_search::Link::Ask | server_search::Link::NotConnected { retry: true })
            }
            None if id == "ui.copySelection" => self.text_selection.any(),
            None if id == "ui.showAttachmentMessage" => attachment_preview::can_show_message(self),
            // The Calendar's Copy: the Calendar in front, nothing of the window's own over it, and
            // a set to take. A hint only — `execute` runs the command without asking, so
            // `ui.calendarCopy` itself meets every guard again, and says why it can't.
            None if id == "ui.calendarCopy" => calendar_view::copy_ready(self),
            // Cut stages the same selected set; it does not move or remove anything yet.
            None if id == "ui.calendarCut" => calendar_view::copy_ready(self),
            // Paste needs the same calendar in front, a clipboard of this mailbox whose events are
            // still the ones it took, and a time picked to put them at. A hint only, as above.
            None if id == "ui.calendarPaste" => calendar_view::paste_ready(self),
            None if matches!(id, "ui.encryptMailbox" | "ui.decryptMailbox" | "ui.encryptionLeftovers" | "ui.showRecoveryKey") => {
                mailbox_encryption::enabled(self)
            }
            None if id == "ui.openDataFolder" => self.services.data_folder.is_some() && !self.data_removed,
            None if id == "ui.replaceStoredMailbox" => opening::replace_refused(self).is_none(),
            None if id == "ui.downloadStoredMailbox" => opening::download_refused(self).is_none(),
            None if id == attachment_open::OPEN_DRAFT => {
                self.session.compose.as_ref().is_some_and(|c| !c.attachments.is_empty())
                    && (self.services.open_file.is_some() || self.services.download.is_some())
            }
            None => UI_COMMANDS.iter().any(|c| c.0 == id),
        }
    }

    /// Put `next` in place of the dialog that is open. A dialog a compose window opened stays
    /// that window's only until the dialog is replaced: the window that opened this one claims it
    /// afterwards ([`windows::compose_window`]), and any other replacement is the main window's,
    /// drawn over the main window rather than over the compose window the previous one belonged to.
    /// The rules for that owner are on [`windows::Windows::dialog_for`].
    /// A form with changes that aren't saved stays until the owner has said that they may go: there
    /// is one dialog for all the windows, and another window than the form's isn't blocked by it.
    /// What the owner does in another window than the dialog's leaves it there, whatever it is: its
    /// window comes forward instead. One dialog at most waits for a form to go. `false`: `next` was
    /// refused, as the status bar says.
    pub(crate) fn set_dialog(&mut self, next: Option<dialogs::Dialog>) -> bool {
        let Some(next) = next else {
            self.dialog_next = None;
            self.replace_dialog(None);
            return true;
        };
        // (Whatever command of an agent's brings it up.)
        if let Some(why) = agent_gate::dialog_refused(self, &next) {
            self.brought.refused = Some(why);
            return false;
        }
        let here = Some(module_window::here()).filter(|window| *window != 0).map(windows::DialogOwner::Module);
        let owner = windows::dialog_owner(self);
        let by_owner = here.is_some() || self.by_hand && matches!(owner, Some(windows::DialogOwner::Module(_)));
        if self.dialog.is_some() && (self.dialog_next.is_some() || by_owner && here != owner) {
            self.windows.dialog_front = true;
            self.status(tl!(DIALOG_OPEN));
            return false;
        }
        if matches!(&self.dialog, Some(dialogs::Dialog::Form(form)) if form.changed()) {
            self.dialog_next = Some(dialogs::Next { dialog: next, owner: here, asked: false });
            return true;
        }
        self.replace_dialog(Some(next));
        true
    }

    /// [`MailApp::set_dialog`] for a command that waits for the dialog's answer: what it answers
    /// meanwhile, or that the dialog was refused.
    pub(crate) fn ask_in(&mut self, dialog: Option<dialogs::Dialog>, pending: &str) -> Result<Value, String> {
        if let Some(why) = dialog.as_ref().and_then(|dialog| agent_gate::dialog_refused(self, dialog)) {
            return Err(why);
        }
        if self.set_dialog(dialog) { Ok(json!({"pending": pending})) } else { Err(tl!(DIALOG_OPEN).to_string()) }
    }

    /// The dialog that waited for a form to go ([`MailApp::dialog_next`]) comes up in its place.
    pub(crate) fn show_next_dialog(&mut self) {
        let Some(next) = self.dialog_next.take() else { return };
        self.replace_dialog(Some(next.dialog));
        if let Some(owner) = next.owner {
            self.windows.claim_dialog(owner);
        }
    }

    fn replace_dialog(&mut self, next: Option<dialogs::Dialog>) {
        self.windows.dialog_gen = self.windows.dialog_gen.wrapping_add(1);
        self.question_by_hand =
            ((self.by_hand || module_window::here() != 0) && !self.driven && !self.control_recent()).then_some(self.windows.dialog_gen);
        self.windows.dialog_for = None;
        self.let_go_of_pin_question();
        self.dialog = next;
    }

    /// A smartcard's PIN question put aside for another dialog, or closed, unanswered: the signing
    /// host is told, as Cancel tells it, so that the card is asked about again when a signature
    /// next wants it (#30).
    fn let_go_of_pin_question(&mut self) {
        if matches!(self.dialog, Some(dialogs::Dialog::SigningPin(_)))
            && let Some(dialogs::Dialog::SigningPin(mut pin)) = self.dialog.take()
        {
            pin.close(self);
        }
    }

    /// Run a command the user asked for (ribbon, shortcut, menu, file drop). A command that needs
    /// input the user hasn't given yet opens its dialog; one that writes a file asks where (or, in
    /// the browser, downloads it); a failure shows in the status bar.
    pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        let params = mailcraft_engine::p::plain_numbers(params);
        // Cleared again in `execute`. A refusal said before that (another window's mailbox, a
        // message that can't be left) must not repeat an earlier command's words.
        self.last_error = None;
        if self.opening.is_some() {
            return Err(opening::STILL_OPENING.into());
        }
        // MailCraft's data is being removed (#1876): nothing is asked or opened meanwhile, and the
        // status bar says why (a box of its own would hold the quit after it).
        if self.data_removal.is_some() {
            let said = tl!("MailCraft's data is being removed").to_string();
            self.status(said.clone());
            return Err(said);
        }
        if self.mailbox_encryption.converting() {
            let said = tl!("The mailbox's encryption is being changed").to_string();
            self.status(said.clone());
            return Err(said);
        }
        // Another window's mailbox is refused before anything is asked or read (#517).
        if let Some(e) = opening::claim_refused(self, id, &params) {
            self.say_refused(id, &e);
            return Err(e);
        }
        // Nor does another mailbox take away a dialog in a Calendar or People window (#287).
        if let Some(e) = windows::dialog_refuses(self, id) {
            self.status(e.clone());
            return Err(e);
        }
        // Undo (Ctrl+Z) while Undo Send's wait runs takes the message back, as the bar's button does (#950).
        if id == "edit.undo" && self.session.undo_send_wait().is_some() && self.session.undo_send_latest() {
            return self.run("compose.undoSend", json!({}));
        }
        // (Whether one occurrence or the series was meant when a recurring item was opened.)
        let params = dialogs::as_opened(self, id, params);
        // A print's header in the interface language.
        let params = printing::with_labels(id, params);
        // A message being written isn't let go of without a word (#442).
        if dialogs::leaves_message(self, id, &params) {
            return self.ask_in(Some(dialogs::leaving(self, id, params)), "discardDraft");
        }
        // Input the control channel injected never turns Encrypt off for the owner (#30 part 7); a
        // command it runs directly is refused the same in `control`.
        if let Some(refused) = encryption::refused_when_driven(self, id, &params) {
            return Err(refused);
        }
        // What an agent wrote or changed is mailed by a click on its Send, or by a yes of its own; and nothing
        // is by an agent's input alone.
        if let Some(ask) = agent_gate::send_question(self, id, &params) {
            return ask;
        }
        // Send with Encrypt on and a recipient with no Public key stops, naming them: Send
        // unencrypted, Remove or Cancel (#30 R18). The owner's press only; the engine refuses it for
        // everybody else.
        if id == "compose.send"
            && self.dialog.is_none()
            && self.by_hand
            && let Some(stop) = encryption::before_send(self)
        {
            return self.ask_in(Some(dialogs::Dialog::EncryptStop(Box::new(stop))), "encryptStop");
        }
        // What is selected is what the reading pane shows (#727): the message being written there
        // goes to Drafts first, as leaving it does.
        if let Err(e) = windows::compose_window::leave_for_selection(self, id, &params) {
            self.say_refused(id, &e);
            return Err(e);
        }
        // A message whose body isn't here yet is fetched before its Print dialog opens, which
        // then prints it whole (and not its preview).
        if id == "file.print"
            && let Some(r) = self.fetch_first(id, &params)
        {
            if let Err(e) = &r {
                self.say_refused(id, e);
            }
            return r;
        }
        if let Some(name) = dialogs::input_dialog(id, &params)
            && self.enabled(id)
        {
            // An appointment or a meeting has a window of its own to be filled in.
            if let Some(opened) = windows::open_form(self, name, &params) {
                return opened;
            }
            // Rename Folder without a name (the ribbon's button, F2) asks for the new name of the folder
            // in view: the folder dialog opens as New Folder unless it is told to rename (the folder
            // pane's own Rename Folder… says so already).
            let asked = match (id, params.clone()) {
                ("folder.rename", Value::Object(mut map)) => {
                    map.insert("mode".into(), json!("rename"));
                    Value::Object(map)
                }
                ("folder.rename", Value::Null) => json!({"mode": "rename"}),
                (_, asked) => asked,
            };
            let dialog = dialogs::open_dialog(self, name, &asked);
            let asked = self.ask_in(dialog, name)?;
            // Folder Properties (Task Recurrence too) asks the engine first: when the engine refuses, there is no
            // dialog, and the command runs below so that the refusal is said as any command's is.
            if self.dialog.is_some() || !matches!(name, "folderProperties" | "wordCount" | "print" | "senders" | "taskRecurrence" | "snooze") {
                return Ok(asked);
            }
        }
        // A message not fetched yet is fetched first, and then the command goes on (R3.2); one that
        // can't be is said, as a refusal of the command's own would be.
        if let Some(r) = self.fetch_first(id, &params) {
            if let Err(e) = &r {
                self.say_refused(id, e);
            }
            return r;
        }
        if let Some(r) = files::intercept(self, id, &params) {
            return r;
        }
        // Before a message goes (#509): a recipient who looks like somebody the owner writes to,
        // or people outside the organisation who would see each other.
        // A yes holds for the message as it was asked about.
        let params = if id == "compose.send" { send_warnings::settle(self, params) } else { params };
        if id == "compose.send"
            && let Some(ask) = send_warnings::question(self, &params)
        {
            let mut params = if params.is_object() { params } else { json!({}) };
            // The message asked about is the one that goes, whichever is current when the owner answers.
            if params.get("compose").is_none()
                && let (Some(compose), Some(map)) = (self.session.compose_id(), params.as_object_mut())
            {
                map.insert("compose".into(), json!(compose));
            }
            let asked = send_warnings::asked_about(self, &params);
            if let Some(map) = params.as_object_mut() {
                map.insert(send_warnings::ASKED_ABOUT.into(), asked);
            }
            return self.ask_in(Some(dialogs::Dialog::Confirm { command: id.to_string(), params, ask: Box::new(ask) }), "confirm");
        }
        // Unsubscribing from several messages' lists (#1207): the question says what goes, as the
        // engine says it, each request by mail with its address and subject; a yes goes with
        // the messages and the requests it listed, whatever is selected by then.
        if id == "ui.unsubscribeMany" && params.get("confirmed").and_then(Value::as_bool) != Some(true) {
            // (Refused before the question, it is said as any refusal is: the menu drops the error.)
            let (ask, params) = match reading::unsubscribe::question_many(self, &params) {
                Ok(asked) => asked,
                Err(e) => {
                    self.say_refused(id, &e);
                    return Err(e);
                }
            };
            return self.ask_in(Some(dialogs::Dialog::Confirm { command: id.to_string(), params, ask: Box::new(ask) }), "confirm");
        }
        // In the browser, File › New and File › Open's first step: a copy of the mailbox kept
        // there, which the next save writes over (`opening::replaces_kept`).
        if params.get("downloadStored").and_then(Value::as_bool) == Some(true) && opening::replaces_kept(self, id, &params) {
            return opening::copy_before_replacing(self, id, params).inspect_err(|e| self.status(e.clone()));
        }
        // What can't be taken back is asked about first, once.
        // (An answer to an invitation in the mail has a question of its own.)
        if params.get("confirmed").and_then(Value::as_bool) != Some(true)
            && let Some(ask) = reading::invitation_question(self, id, &params).unwrap_or_else(|| dialogs::confirmation(self, id, &params))
        {
            let params = if params.is_object() { params } else { json!({}) };
            // What the question named is what goes ahead, though the selection changes while it
            // is open (#620).
            let params = dialogs::pin_targets(self, id, params);
            let mut ask = ask;
            if let Err(why) = dialogs::bind_calendar(self, id, &params, &mut ask) {
                self.status(why.clone());
                return Err(why);
            }
            return self.ask_in(Some(dialogs::Dialog::Confirm { command: id.to_string(), params, ask: Box::new(ask) }), "confirm");
        }
        let named = mailcraft_engine::p::id(&params, "id");
        // (A move in the list is the owner's choice only when it moved: see below.)
        let focus_before = self.session.sel.focus();
        // The copy File › New or File › Open downloaded must still be what the browser keeps.
        match opening::copy_still_stored(self, id, &params) {
            Ok(copied) => self.swap_copied = copied,
            Err(e) => {
                self.status(e.clone());
                return Err(e);
            }
        }
        // Check Names pressed by the owner looks names up in the address list too ([`check_names`]).
        // (Not for keys a script put in through the control channel: nothing is looked up for it.)
        let checking_names = !self.driven && id == "compose.checkNames" && params.get("found").is_none() && params.get("pick").is_none();
        let opening_file = (id == "file.open").then(|| params.get("path").and_then(Value::as_str).map(str::to_string)).flatten();
        // Where a message it opens goes (#286): the reading pane, or a window of its own when File ›
        // Options says so or the caller asked for one.
        let place = self.windows.place.take().or_else(|| windows::compose_window::hint(self, id));
        // Check for Updates pressed by the owner checks whether the daily check is on or not.
        // So are Restart to update and Go back, which are the owner's clicks alone.
        let r = match id {
            updates::CHECK => self.check_for_updates(true),
            updates::RESTART => self.restart_to_update(),
            updates::GO_BACK => self.go_back_a_version(),
            // Marking a key Verified and removing the owner's own key: the owner's press alone.
            // So is giving up the names of sign-ins that may still be in the store.
            "ui.markKeyVerified" | "ui.removePrivateKey" | "ui.rememberSignIn" => match security::owners_press(self, id, &params) {
                Some(r) => r,
                None => self.execute(id, params),
            },
            // Replace the Stored Mailbox's first step pressed by the owner: its second question
            // comes once the copy is downloaded (`execute` never asks).
            "ui.replaceStoredMailbox" if params.get("download").and_then(Value::as_bool) == Some(true) => opening::download_then_ask(self, params),
            // Another mailbox file is read in the background, and opens once it is.
            "file.open" if opening::reads_ahead(self, &params) => opening::read_ahead(self, &params),
            // The Calendar's Paste pressed by the owner: the window's own Paste, asking whatever a
            // paste asks and keeping the cut with the question. The way in by `execute` is the
            // other one, and never asks.
            "ui.calendarPaste" => calendar_view::paste_owner(self, &params),
            // The owner's click alone; `execute` refuses.
            "ui.encryptMailbox" | "ui.decryptMailbox" | "ui.encryptionLeftovers" | "ui.showRecoveryKey" => mailbox_encryption::asked(self, id),
            // By hand the files and the sign-ins go on a thread of their own, the window showing
            // what is going (#1876); a script's `execute` waits for the report. (Its refusals are
            // said below like any other.)
            "ui.removeAllData" if !cfg!(target_arch = "wasm32") => self.start_data_removal(),
            _ => {
                self.windows.place = place;
                let r = self.execute(id, params);
                self.windows.place = None;
                r
            }
        };
        // View Source pressed by the owner: its window, with what it answered.
        if let (Ok(v), "mail.viewSource" | "mail.details") = (&r, id) {
            self.show_source(v);
        }
        // Sent from a shared mailbox (#70): pressing Send is the owner asking for it to go.
        if matches!(id, "compose.send" | "compose.sendLater")
            && let Ok(v) = &r
            && let Some(sent) = v.get("id").and_then(Value::as_u64)
        {
            self.shared_send_pressed_in(sent);
            // From a JMAP account whose secret isn't at hand: it is asked for (M6).
            self.jmap_send_pressed(sent);
        }
        if checking_names && let Ok(v) = &r {
            self.check_names_pressed(v);
        }
        if id.starts_with("calendar.") {
            self.ran = (self.ran.0.wrapping_add(1), id.to_string(), r.clone());
        }
        // A mailbox file the owner opened is a recent one once it is open, not while it is still
        // being read or waits for a save; and File closes then.
        if let (Some(path), Ok(v)) = (&opening_file, &r)
            && v.get("pending").is_none()
        {
            files::remember_recent(self, path);
        }
        match &r {
            Err(e) => self.say_refused(id, e),
            Ok(v) => {
                if let Some(msg) = feedback(id, v).or_else(|| self.stays_here_note(id, v)) {
                    self.status(msg);
                }
            }
        }
        // Help's pages, and Feedback's window, for the owner's click.
        send_receive::after_owner(self, id, &r);
        // And closing a conversation, which may select its row (#503).
        if keys::MOVES_IN_LIST.contains(&id) || id == "mail.collapseConversation" {
            self.reveal_selection = true;
        }
        // The owner's own click or key on a row picks the message in focus ([`MailApp::owner_picks`]).
        if r.is_ok() && !self.driven && !self.control_recent() {
            let focus = self.session.sel.focus();
            // The message the click named (when it is still the one in focus: a Ctrl+click that
            // took it out of the selection names none), or the row a move went to.
            let chose = if id == "mail.select" {
                named.filter(|n| focus == Some(*n))
            } else if keys::MOVES_IN_LIST.contains(&id) {
                // Down on the last row (Home on the first…) chose nothing: what is in focus is
                // whoever put it there, perhaps an agent.
                focus.filter(|_| focus != focus_before)
            } else {
                None
            };
            if let Some(chose) = chose {
                self.owner_picks(chose);
            }
        }
        // The owner's forward is ready for its recipients, including when the
        // control that opened it still has the keyboard.
        if !self.driven
            && self.session.agent.is_none()
            && matches!(id, "mail.forward" | "mail.forwardAsAttachment")
            && let Ok(answer) = &r
        {
            self.recipient_focus_wanted = answer.get("compose").and_then(Value::as_u64);
        }
        // Formatting keeps the keyboard where the owner is typing, and so does Show/Hide ¶.
        // If a header field has it, the ribbon still does that work without moving the keyboard
        // out of that field.
        let format_body = (id.starts_with("format.") || id == "ui.showFormattingMarks")
            && self.ctx.as_ref().zip(self.session.compose_id()).is_none_or(|(ctx, compose)| compose::focused_header(ctx, compose).is_none());
        // What was done to the text being written leaves the keyboard in it: the message's own
        // format is the message's, whatever else is open (#580); the rest act on the text the
        // commands edit.
        if r.is_ok() && matches!(id, "compose.formatHtml" | "compose.formatPlain") {
            self.body_focus_wanted = self.session.compose_id();
        } else if r.is_ok()
            && (format_body
                || matches!(id, "compose.link" | "compose.undo" | "compose.redo" | "edit.paste" | "compose.editQuote" | "compose.removeQuote"))
        {
            self.want_body_focus();
        }
        r
    }

    /// The text the commands act on takes the keyboard back at its next frame: the signature open
    /// in File › Signatures while there is one (#580), else the body of the current message being
    /// written.
    pub(crate) fn want_body_focus(&mut self) {
        if self.session.signature_edit.is_some() {
            self.signature_focus_wanted = true;
        } else {
            self.body_focus_wanted = self.session.compose_id();
        }
    }

    /// Whether the body of the current message being written is to take the keyboard back now; asked once.
    pub(crate) fn take_body_focus(&mut self) -> bool {
        self.body_focus_wanted.take().is_some_and(|id| Some(id) == self.session.compose_id())
    }

    /// Whether the signature open in File › Signatures is to take the keyboard back now; asked once.
    pub(crate) fn take_signature_focus(&mut self) -> bool {
        std::mem::take(&mut self.signature_focus_wanted) && self.session.signature_edit.is_some()
    }

    /// Command `id` was refused with `e`: said in the status bar, in the interface language (the
    /// engine's refusal, its template filled; any other text looked up whole), and, when the
    /// owner has just done it by hand, in a message box too, as Outlook does (#152).
    fn say_refused(&mut self, id: &str, e: &str) {
        let said = self.refusal_said(e);
        if self.by_hand && refusal_worth_a_box(id, e) {
            self.refused = Some(said.clone());
        }
        self.status(said);
    }

    /// What a dialog or the status bar says of `e`, the refusal of the command just run: in the
    /// window's language, as the engine gave its words.
    pub(crate) fn refusal_said(&mut self, e: &str) -> String {
        file_names::names_only(&match self.last_error.take() {
            Some(err) if err.to_string() == *e => err.in_lang(i18n::current()),
            _ => tl!(e).to_string(),
        })
    }

    /// Run a command for a script or an agent (control channel, MCP bridge): never asks first.
    /// UI-level commands (`ui.*`) are handled here, the rest by the engine.
    pub fn execute(&mut self, id: &str, params: Value) -> Result<Value, String> {
        let params = mailcraft_engine::p::plain_numbers(params);
        // A refusal belongs to the command running now. One left by an earlier command must not
        // be shown for this one, in a dialog or in the status bar.
        self.last_error = None;
        // The files and sign-ins are going on their thread: nothing else runs until they are gone.
        if self.data_removal.is_some() {
            return Err(tl!("MailCraft's data is being removed").to_string());
        }
        if self.opening.is_some() {
            return Err(opening::STILL_OPENING.into());
        }
        // The mailbox file is being written in its other form: another isn't opened meanwhile. (What
        // a synchronisation brings is still taken in, and saved after.)
        if self.mailbox_encryption.converting() && matches!(id, "file.open" | "file.new" | "file.save" | "file.saveAs" | "ui.removeAllData") {
            return Err(tl!("The mailbox's encryption is being changed").to_string());
        }
        // No account switches to Graph under a run ([`graph_switch`]).
        if id == "account.graphSwitch"
            && let Some(why) = graph_switch::refused(self, &params)
        {
            return Err(why);
        }
        // Another window's mailbox is neither opened nor written over, and what is under way here
        // stays as it is (#517).
        if let Some(e) = opening::claim_refused(self, id, &params).or_else(|| windows::dialog_refuses(self, id)) {
            return Err(e);
        }
        // Whatever replaces the mailbox gives up one being read in the background, which would
        // otherwise take the place of this one later.
        if matches!(id, "file.open" | "file.new") {
            opening::cancel_ahead(self);
        }
        let was_open = self.session.mailbox_place();
        if let Some(r) = self.ui_command(id, &params) {
            return r;
        }
        // (The main window's: the reading pane's message being written, #286.)
        let composing = windows::compose_window::pane_compose(self).is_some();
        // The accounts as they are, to be compared with what the command makes of them: whatever
        // changes one, and however its params spell it, is seen.
        let accounts = (self.session.openings(), self.session.mailbox.each_account().cloned().collect::<Vec<_>>());
        if let Some(r) = self.through_saver(id, &params) {
            return r;
        }
        if let Some(r) = send_receive::before(self, id) {
            return r;
        }
        // No room for the window a message would open in (#286).
        if let Err(e) = windows::compose_window::before_run(self, id, &params) {
            self.windows.place = None;
            return Err(e);
        }
        let before: Vec<u64> = self.session.all_composing().map(|c| c.id).collect();
        let signature = self.session.signature_edit.as_ref().map(|e| e.signature.name.clone());
        let signature_change = signature_files::before_command(self, id, &params);
        signature_files::prepare(self);
        // Closing saves first, then takes the compose away: mark an agent's message now so that
        // save keeps the draft as one an agent started (#1584).
        if mailcraft_engine::cmd::compose::leaves(id) {
            self.mark_agent_composes_before_close(id, &params);
        }
        // Whether it is the owner's hand goes along as a fact (an agent's says so itself, `agent_gate`).
        let whose = self.session.by_owner;
        if self.session.agent.is_none() {
            self.session.by_owner = Some(mailbox_encryption::by_owner(self));
        }
        let r = self.session.run(id, &params);
        self.session.by_owner = whose;
        // Said here too: a window that closes saves through this, and shows no answer.
        if let Ok(answer) = &r
            && answer.get("clearCopyLeft").and_then(Value::as_bool) == Some(true)
        {
            self.status(encryption::copy_left_note());
        }
        if r.is_ok() {
            signature_files::after_command(self, id, &params, signature_change);
        }
        // (A contacts server no longer used may leave changes that were never sent, #209 D9.)
        // (`account.graphSwitch` names its account `account`.)
        if matches!(id, "account.edit" | "account.oauthRestoreDefaults" | "account.davSet" | "account.davOff" | "account.graphSwitch")
            && let Ok(answer) = &r
            && let Some(account) = mailcraft_engine::p::id(&params, if id == "account.graphSwitch" { "account" } else { "id" })
        {
            dav_settings::say_lost(self, account, answer);
            self.note_categories_answers();
        }
        // A request for the keyboard is the open signature's alone: one closed, replaced or
        // opened again (`signature.open`, `signature.close`, an undo) takes it with it (#580); one
        // left open by a refusal keeps it.
        if (r.is_ok() && matches!(id, "signature.open" | "signature.close"))
            || self.session.signature_edit.as_ref().map(|e| &e.signature.name) != signature.as_ref()
        {
            self.signature_focus_wanted = false;
            // What was said of its changes was said of those alone, too.
            self.signature_held = None;
        }
        if matches!(id, "file.open" | "file.new") {
            let copied = self.swap_copied.take();
            if r.is_ok() {
                opening::after_swap(self, copied);
                // What the last mailbox's documents refused is not this one's; the same mailbox
                // opened again keeps what was said, which nothing else will say again.
                if id == "file.new" || self.session.mailbox_place() != was_open {
                    self.forget_refused_documents();
                }
                // Draft ids belong to the mailbox they were saved in. Two mailboxes with no
                // path both have none, so this cannot wait on the path (#1584).
                self.quote_auto_edited.clear();
                self.quote_owner_opened.clear();
                self.quote_agent_started.clear();
                self.quote_agent_drafts.clear();
            }
        }
        self.drop_secrets_if_replaced();
        self.last_error = r.as_ref().err().cloned();
        let r = r.map_err(|e| e.to_string());
        // A message it opened goes where it is to: the reading pane or a window of its own.
        let r = windows::compose_window::after_run(self, id, &before, r);
        // Work Offline, File › Account.
        send_receive::after(self, id, &r);
        // A subscribed calendar's address, which only this window keeps (#209).
        self.subscribed_after(id, &params, &r);
        // The module the engine answered opens in a window of its own (#287).
        let r = if id == "view.newWindow" { r.and_then(|answer| module_window::open(self, &answer)) } else { r };
        // Asked for the reminders: their window comes up, due or not.
        if r.is_ok() && id == "view.reminders" {
            self.reminders.asked_for = true;
        }
        // Automatic replies (File › Info): read on the server, or changed there, by the host.
        let r = self.auto_replies_after(id, r);
        // A calendar opened by address (#70), from the dialog or a script: read at once.
        if let (Ok(opened), "calendar.openShared") = (&r, id)
            && let Some(account) = opened.get("account").and_then(Value::as_u64)
        {
            self.read_opened_now(account);
        }
        // The copy of a shared mailbox's calendar shown again (#70): the account's list brings it
        // back at once.
        if let (Ok(shown), "calendar.hideListedCopy") = (&r, id)
            && shown.get("hidden").and_then(Value::as_bool) == Some(false)
            && let Some(account) = shown.get("account").and_then(Value::as_u64)
        {
            // (Kept both when asked: it is here already, and nothing need be asked.)
            let address = shown.get("address").and_then(Value::as_str).unwrap_or_default();
            let here = self
                .session
                .mailbox
                .calendars
                .iter()
                .any(|c| c.origin.account == account && c.owner.as_ref().is_some_and(|o| o.address.trim().eq_ignore_ascii_case(address)));
            if !here {
                self.read_opened_now(account);
            }
        }
        // Outlook's Favorites are wanted again: they are read at once.
        if r.is_ok() && id == "view.favorites" && params.get("own").and_then(Value::as_bool) == Some(false) {
            for account in self.session.mailbox.accounts.iter().map(|a| a.id).collect::<Vec<_>>() {
                self.favorites_due(account);
            }
        }
        // (Another mailbox's accounts are no later state of these: `drop_secrets_if_replaced`, above.)
        let mut secrets_said = None;
        if r.is_ok() && accounts.0 == self.session.openings() {
            secrets_said = self.after_accounts_changed(id, &accounts.1);
        }
        // An appointment of its calendar server's that stays on this computer.
        if let Ok(answer) = &r
            && matches!(id, "account.remove" | "sync.forgetRemote")
        {
            let lines = dav_contacts_job::messages(answer);
            if id == "sync.forgetRemote" {
                self.say_dav(mailcraft_engine::p::id(&params, "account").unwrap_or_default(), lines);
            } else if !lines.is_empty() {
                // (No account is left to keep it with. After what was said of a sign-in that may have stayed.)
                self.status(secrets_said.into_iter().chain(lines).collect::<Vec<_>>().join(" "));
            }
        }
        // A new arrangement moves the rows: the list scrolls to the selected message, from the
        // window's menus and keys as from an agent through the control channel (#1511). With
        // nothing selected it stays where it is.
        if r.is_ok() && keys::REARRANGES_LIST.contains(&id) {
            self.reveal_selection = true;
            self.reveal_centered = true;
        }
        // Starting to write brings up the Message tab; finishing goes back to Home.
        if r.is_ok() && composing != windows::compose_window::pane_compose(self).is_some() {
            self.ui.tab = if composing { "Home".into() } else { "Message".into() };
            self.ui.backstage = false;
        }
        // Keep the draft ids of messages an agent or a script started, so closing and opening
        // the draft later still leaves the original (#1584).
        if r.is_ok() {
            let drafts: Vec<Id> =
                self.quote_agent_started.iter().filter_map(|&compose| self.session.composing_by_id(compose).and_then(|c| c.draft)).collect();
            self.quote_agent_drafts.extend(drafts);
        }
        // Only a reply or forward the owner opened folds the original in on open (#1584).
        // One an agent or a script started stays unfolded even if the owner later opens it.
        if r.is_ok()
            && matches!(id, "mail.reply" | "mail.replyAll" | "mail.replyAndDelete" | "mail.forward" | "mail.editDraft")
            && let Ok(answer) = &r
            && let Some(compose) = answer.get("compose").and_then(Value::as_u64)
        {
            self.quote_owner_opened.retain(|&kept| self.session.composing_by_id(kept).is_some());
            self.quote_agent_started.retain(|&kept| self.session.composing_by_id(kept).is_some());
            let agent_draft = answer
                .get("draft")
                .and_then(Value::as_u64)
                .is_some_and(|d| self.quote_agent_drafts.contains(&d) || self.session.mailbox.message(d).is_some_and(|m| m.agent_started));
            if self.driven || self.session.agent.is_some() || agent_draft {
                self.mark_agent_compose(compose);
            } else if !self.quote_agent_started.contains(&compose) {
                self.quote_owner_opened.insert(compose);
            }
        }
        r
    }

    /// Remember that `compose` was started by an agent or a script, on the message being written
    /// and, once it is saved, on the draft (#1584).
    fn mark_agent_compose(&mut self, compose: u64) {
        self.quote_agent_started.insert(compose);
        if let Some(c) = self.session.composing_by_id_mut(compose) {
            c.agent_started = true;
        }
        if let Some(draft) = self.session.composing_by_id(compose).and_then(|c| c.draft) {
            self.quote_agent_drafts.insert(draft);
        }
    }

    /// Before a command that closes messages being written: those an agent started keep that
    /// mark, so Save Draft on the way out writes it on the draft (#1584).
    fn mark_agent_composes_before_close(&mut self, id: &str, params: &Value) {
        let closing: Vec<u64> = mailcraft_engine::cmd::compose::closed_by(&self.session, id, params)
            .iter()
            .filter(|c| c.agent_started || self.quote_agent_started.contains(&c.id))
            .map(|c| c.id)
            .collect();
        for compose in closing {
            self.mark_agent_compose(compose);
        }
    }

    /// Open a message from outside the message list (a task, a contact's recent mail): in Mail, in
    /// its folder's All tab with no search, the list scrolled to it (#485).
    pub(crate) fn open_in_mail(&mut self, id: Id) {
        // A selection that is refused (the message being written in the reading pane can't be
        // saved, #727) leaves everything as it was: nothing is switched to, nothing scrolled to.
        if self.run("mail.select", json!({"id": id, "elsewhere": true})).is_err() {
            return;
        }
        self.ui.backstage = false;
        let _ = self.run("view.mail", json!({}));
        self.reveal_selection = true;
    }

    fn ui_command(&mut self, id: &str, p: &Value) -> Option<Result<Value, String>> {
        if let Some(result) = signature_files::command(self, id, p) {
            return Some(result);
        }
        let s = |k: &str| p.get(k).and_then(Value::as_str);
        let b = |k: &str| p.get(k).and_then(Value::as_bool);
        if let Some(r) = security::command(self, id, p) {
            return Some(r);
        }
        if let Some(r) = spelling::command(self, id, p) {
            return Some(r);
        }
        Some(match id {
            "ui.encryptMailbox" | "ui.decryptMailbox" | "ui.encryptionLeftovers" | "ui.showRecoveryKey" => mailbox_encryption::refuse(),
            "ui.removeAllData" => self.remove_all_data(),
            "ui.openDataFolder" => self.open_data_folder(),
            "ui.replaceStoredMailbox" => opening::replace_stored(self, p),
            "ui.downloadStoredMailbox" => opening::download_stored(self),
            "ui.confirmServers" => self.confirm_servers(),
            "ui.dismissSettingsNotice" => settings_notice::dismiss(self),
            "ui.dismissKeptUnsavedNotice" => kept_unsaved::dismiss(self),
            "ui.dismissSoftwareNotice" => software::dismiss(self),
            "ui.tab" => {
                let Some(tab) = s("tab") else { return Some(Err("missing `tab`".into())) };
                if tab == "File" {
                    if !self.ui.backstage {
                        self.ui.backstage_page = "info".into();
                    }
                    self.ui.backstage = true;
                } else if ribbon::tabs(self).contains(&tab) {
                    self.ui.tab = tab.to_string();
                    self.ui.backstage = false;
                    self.ui.ribbon_collapsed = false;
                } else {
                    return Some(Err(format!("no ribbon tab \"{tab}\"")));
                }
                Ok(json!({"tab": self.ui.tab}))
            }
            "ui.backstage" => {
                let was_open = self.ui.backstage;
                self.ui.backstage = b("value").unwrap_or(!self.ui.backstage);
                // As in Outlook, File opens on Info; a page is kept only while it stays open.
                if self.ui.backstage && !was_open {
                    self.ui.backstage_page = "info".into();
                }
                if let Some(page) = s("page") {
                    if !backstage::PAGES.iter().any(|(code, _, _)| *code == page) {
                        return Some(Err(format!("no File page \"{page}\"")));
                    }
                    self.ui.backstage_page = page.to_string();
                }
                Ok(json!({"value": self.ui.backstage, "page": self.ui.backstage_page}))
            }
            "ui.swipeAction" => {
                let Some(action) = s("action").and_then(swipe::Action::from_code) else {
                    return Some(Err("`action` must be none, delete, archive, read or flag".into()));
                };
                match s("direction") {
                    Some("left") => self.ui.swipe_left = action,
                    Some("right") => self.ui.swipe_right = action,
                    _ => return Some(Err("`direction` must be left or right".into())),
                }
                Ok(json!({"action": action.code()}))
            }
            "ui.repliesInWindow" => {
                let value = match switched(p, self.ui.replies_in_window) {
                    Ok(value) => value,
                    Err(e) => return Some(Err(e)),
                };
                self.ui.replies_in_window = value;
                Ok(json!({"value": value}))
            }
            "ui.showBcc" | "ui.showCc" => {
                let field = if id == "ui.showBcc" { &mut self.ui.show_bcc } else { &mut self.ui.show_cc };
                match switched(p, *field) {
                    Ok(value) => {
                        *field = value;
                        Ok(json!({"value": value}))
                    }
                    Err(e) => return Some(Err(e)),
                }
            }
            "ui.removeTrackingCodes" => flip(&mut self.ui.remove_tracking_codes, p),
            "ui.attachmentPictures" => {
                let value = match switched(p, self.ui.attachment_pictures) {
                    Ok(value) => value,
                    Err(e) => return Some(Err(e)),
                };
                self.ui.attachment_pictures = value;
                Ok(json!({"value": value}))
            }
            "ui.lightMessages" => {
                self.ui.light_messages = b("value").unwrap_or(!self.ui.light_messages);
                Ok(json!({"value": self.ui.light_messages}))
            }
            // Hidden in the pane, All Accounts isn't put in view from elsewhere either (command
            // search, the CLI, an agent), but for a row of it that is a favourite: the refusal says
            // why. (A `kind` that is none is refused by the command itself.)
            "view.allAccounts"
                if s("kind")
                    .map_or(Some(mailcraft_model::FolderKind::Inbox), mailcraft_model::FolderKind::parse)
                    .is_some_and(|kind| mailcraft_engine::unified::KINDS.contains(&kind) && !self.all_accounts_opens(kind)) =>
            {
                Err(tl!(
                    "All Accounts is hidden in the Folder Pane, and this list isn't in Favorites. Show it again with View › Layout › All Accounts"
                )
                .to_string())
            }
            "ui.pinFavorites" => match flip(&mut self.ui.pin_favorites, p) {
                Ok(value) => Ok(value),
                Err(e) => return Some(Err(e)),
            },
            "ui.showAllAccounts" => {
                let value = match switched(p, self.ui.show_all_accounts) {
                    Ok(value) => value,
                    Err(e) => return Some(Err(e)),
                };
                self.ui.show_all_accounts = value;
                // Not in the pane, not in view: the folder the list stood for, on its own. (One among
                // the Favorites is still in the pane, and stays.)
                // (In another module, that module stays in front: Mail opens on that folder, without
                // the search typed in the list.)
                if mailcraft_engine::unified::of(&self.session).is_some_and(|kind| !self.all_accounts_opens(kind)) {
                    if self.session.view.module == mailcraft_engine::Module::Mail {
                        let _ = self.execute("folder.select", json!({"id": self.session.view.folder}));
                    } else {
                        self.session.view.unified = None;
                        self.session.view.search.clear();
                        self.session.sel.messages.clear();
                    }
                }
                Ok(json!({"value": value}))
            }
            "ui.lightCompose" => match flip(&mut self.ui.light_compose, p) {
                Ok(value) => Ok(value),
                Err(e) => return Some(Err(e)),
            },
            "ui.collapseRibbon" => {
                self.ui.ribbon_collapsed = b("value").unwrap_or(!self.ui.ribbon_collapsed);
                Ok(json!({"value": self.ui.ribbon_collapsed}))
            }
            "ui.showFormattingMarks" => {
                let value = match switched(p, self.ui.show_formatting_marks) {
                    Ok(value) => value,
                    Err(e) => return Some(Err(e)),
                };
                self.ui.show_formatting_marks = value;
                Ok(json!({"value": value}))
            }
            "ui.ribbonMode" => match s("value").and_then(ribbon::Mode::from_code) {
                Some(mode) => {
                    self.ui.ribbon_mode = mode;
                    Ok(json!({"value": mode.code()}))
                }
                None => Err("`value` is simplified or classic".into()),
            },
            "ui.dialog" => {
                let Some(name) = s("name") else { return Some(Err("missing `name`".into())) };
                // Send/Receive Progress is a panel in the window, not a dialog; the problems are
                // in it, under each account.
                if let Some(panel) = sync_panel::Panel::named(name) {
                    self.sync_panel = Some(panel);
                    return Some(Ok(json!({"panel": "syncProgress"})));
                }
                // The New rule filled in from a message: an id that is none is refused, never
                // taken to mean the selection (#566); one written otherwise (`12.0`) is the form's
                // as the id it is.
                let mut ids = None;
                if name == "rules" {
                    let mut normal = p.clone();
                    for k in ["folder", "id", "message"] {
                        match mailcraft_engine::p::id_strict(p, k) {
                            Err(e) => return Some(Err(e.to_string())),
                            Ok(Some(id)) => {
                                if let Some(o) = normal.as_object_mut() {
                                    o.insert(k.to_string(), json!(id));
                                }
                            }
                            Ok(None) => {}
                        }
                    }
                    ids = Some(normal);
                }
                if self.dialog.is_some() && self.dialog_next.is_some() {
                    return Some(Err(tl!(DIALOG_OPEN).to_string()));
                }
                match dialogs::open_dialog(self, name, ids.as_ref().unwrap_or(p)) {
                    Some(d) => {
                        if let Some(why) = agent_gate::dialog_refused(self, &d) {
                            return Some(Err(why));
                        }
                        if !self.set_dialog(Some(d)) {
                            return Some(Err(tl!(DIALOG_OPEN).to_string()));
                        }
                        self.sync_panel = None;
                        Ok(json!({"dialog": name}))
                    }
                    None => Err(format!("can't open the \"{name}\" dialog now")),
                }
            }
            // A print job on its way keeps its dialog, which says how the job went.
            "ui.closeDialog" if matches!(&self.dialog, Some(dialogs::Dialog::Print(d)) if d.sending(self)) => {
                Err("a print job is on its way: the Print dialog closes when it reports back".into())
            }
            "ui.closeDialog" => {
                self.set_dialog(None);
                self.sync_panel = None;
                Ok(json!({}))
            }
            "ui.theme" => match s("value").and_then(theme::Appearance::from_code) {
                Some(a) => {
                    self.ui.theme = a;
                    Ok(json!({"value": a.code()}))
                }
                None => Err("`value` is light, classicLight, dark or system".into()),
            },
            "ui.animations" => match s("value").and_then(motion::Motion::from_code) {
                Some(m) => {
                    self.ui.animations = m;
                    Ok(json!({"value": m.code()}))
                }
                None => Err("`value` is system, on or off".into()),
            },
            "ui.highContrast" => match p.get("on").and_then(Value::as_bool) {
                Some(on) => {
                    self.ui.high_contrast = on;
                    Ok(json!({"on": on}))
                }
                None => Err("`on` is true or false".into()),
            },
            "ui.accent" => {
                // A colour of the owner's own: "accent": "custom" with "color", or "accent" as
                // "#rrggbb" itself. Without "color", the colour last picked is kept.
                let picked = p.get("color").map(theme::parse_color_value);
                match s("accent").and_then(theme::Accent::from_code) {
                    Some(a) => {
                        if a == theme::Accent::Custom {
                            match picked {
                                None => {
                                    self.ui.accent = theme::Accent::Custom;
                                    Ok(json!({"accent": "custom", "color": theme::hex_string(self.ui.custom_accent_color())}))
                                }
                                Some(Some(c)) => {
                                    self.ui.accent = theme::Accent::Custom;
                                    self.ui.custom_accent = Some(c);
                                    Ok(json!({"accent": "custom", "color": theme::hex_string(c)}))
                                }
                                Some(None) => Err("`color` is \"#rrggbb\" or [r, g, b]".into()),
                            }
                        } else {
                            self.ui.accent = a;
                            Ok(json!({"accent": a.code()}))
                        }
                    }
                    None => match s("accent").and_then(theme::parse_hex_color) {
                        Some(c) => {
                            self.ui.accent = theme::Accent::Custom;
                            self.ui.custom_accent = Some(c);
                            Ok(json!({"accent": "custom", "color": theme::hex_string(c)}))
                        }
                        None => {
                            Err("`accent` is blue, teal, violet, graphite, custom or \"#rrggbb\"; with custom, `color` is \"#rrggbb\" or [r, g, b]"
                                .into())
                        }
                    },
                }
            }
            "ui.darkStyle" => match s("value").and_then(theme::DarkStyle::from_code) {
                Some(style) => {
                    self.ui.dark_style = style;
                    Ok(json!({"value": style.code()}))
                }
                None => Err("`value` is neutral or blue".into()),
            },
            "ui.startView" => match s("value").and_then(start_view::StartView::from_code) {
                Some(start) => {
                    self.ui.start_view = start;
                    Ok(json!({"value": start.code()}))
                }
                None => Err("`value` is mail or last".into()),
            },
            "ui.language" => {
                let code = s("language").unwrap_or_default();
                let lang = i18n::Lang::from_code(code);
                if code.trim().eq_ignore_ascii_case(i18n::AUTO) {
                    self.ui.language = i18n::AUTO.into();
                } else if let Some(lang) = lang.filter(|l| *l == i18n::Lang::Pseudo || i18n::Lang::available().contains(l)) {
                    self.ui.language = lang.code().into();
                } else {
                    let codes: Vec<&str> = i18n::Lang::available().iter().map(|l| l.code()).collect();
                    return Some(Err(format!("`language` is auto or one of: {}", codes.join(", "))));
                }
                self.apply_language();
                Ok(json!({"language": self.ui.language, "inForce": self.language().code()}))
            }
            "ui.interfaceSize" => match p.get("value").and_then(Value::as_f64).and_then(theme::InterfaceSize::from_percent) {
                Some(size) => {
                    self.ui.interface_size = size;
                    Ok(json!({"value": size.percent()}))
                }
                None => Err("`value` is a percentage from 80 to 200".into()),
            },
            "ui.advancedSearch" => advanced_search::command(self, p),
            "ui.previewAttachment" => attachment_preview::command(self, p),
            "ui.showAttachmentMessage" => {
                attachment_preview::close(self);
                Ok(json!({}))
            }
            "ui.focusSearch" => {
                self.search_focus = true;
                self.ui.backstage = false;
                // People searches its own contacts; Calendar's and Tasks' box searches the mail (#555).
                if self.session.view.module != mailcraft_engine::Module::People {
                    let _ = self.session.run("view.mail", &json!({}));
                }
                Ok(json!({}))
            }
            "ui.copyDiagnostics" => {
                let text = report_problem::diagnostics(self);
                if let Some(ctx) = &self.ctx {
                    ctx.copy_text(text.clone());
                }
                self.status(tl!("Diagnostics copied. Nothing was sent."));
                Ok(json!({"text": text}))
            }
            "ui.sync" => {
                // The subscribed calendars are brought up to date with it, when the owner asked
                // for the run (#209).
                if p.get("quiet").and_then(Value::as_bool) != Some(true) {
                    self.refresh_subscribed();
                }
                self.start_sync(p)
            }
            "ui.checkCalendar" => self.check_calendar(p),
            "ui.microsoftClientId" => {
                let id = s("value").unwrap_or_default().trim();
                if id.len() > 200 || !id.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) {
                    return Some(Err(tl!("An application ID is letters, digits and dashes").to_string()));
                }
                self.ui.microsoft_client_id = id.to_string();
                Ok(json!({"value": id}))
            }
            "ui.googleClientId" => {
                let id = s("value").unwrap_or_default().trim();
                if id.len() > 200 || !id.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c)) {
                    return Some(Err(tl!("An application ID is letters, digits and dashes").to_string()));
                }
                self.ui.google_client_id = id.to_string();
                Ok(json!({"configured": !id.is_empty()}))
            }
            "ui.closeToTray" => {
                let value = match p.get("value") {
                    None => !self.ui.close_to_tray,
                    Some(Value::Bool(value)) => *value,
                    Some(_) => return Some(Err("value must be a boolean".into())),
                };
                self.ui.close_to_tray = value;
                Ok(json!({"value": value}))
            }
            "ui.dockBadge" => {
                let value = match p.get("value") {
                    None => !self.ui.dock_badge,
                    Some(Value::Bool(value)) => *value,
                    Some(_) => return Some(Err("value must be a boolean".into())),
                };
                self.ui.dock_badge = value;
                Ok(json!({"value": value}))
            }
            // (The owner's press alone, through `run`: [`security::owners_press`].)
            "ui.rememberSignIn" if p.get("forgetNames").and_then(Value::as_bool) == Some(true) => {
                Err(tl!("Only you can stop tracking sign-ins, in the window").to_string())
            }
            "ui.rememberSignIn" => {
                let on = p.get("value").and_then(Value::as_bool).unwrap_or(!self.ui.remember_sign_in);
                self.ui.remember_sign_in = on;
                if !on {
                    // Switched off: what was kept goes too.
                    self.stop_remembering();
                    self.forget_sealed_sign_ins();
                }
                Ok(json!({"value": on}))
            }
            "ui.desktopAlerts" => {
                let (mail, reminders) = (p.get("newMail"), p.get("reminders"));
                if mail.is_none() && reminders.is_none() {
                    return Some(Err(tl!("Say which: `newMail`, `reminders` (true or false)").to_string()));
                }
                let (Some(mail), Some(reminders)) =
                    (mail.map_or(Some(self.ui.alert_new_mail), Value::as_bool), reminders.map_or(Some(self.ui.alert_reminders), Value::as_bool))
                else {
                    return Some(Err(tl!("`newMail` and `reminders` are true or false").to_string()));
                };
                (self.ui.alert_new_mail, self.ui.alert_reminders) = (mail, reminders);
                Ok(json!({"newMail": mail, "reminders": reminders}))
            }
            "ui.privateTitles" => {
                let on = match p.get("value") {
                    None | Some(Value::Null) => !self.ui.private_titles,
                    Some(value) => match value.as_bool() {
                        Some(on) => on,
                        None => return Some(Err(tl!("`value` is true or false").to_string())),
                    },
                };
                self.ui.private_titles = on;
                Ok(json!({"value": on}))
            }
            "ui.dismissReminder" => {
                let one = mailcraft_engine::p::u64(p, "event").zip(s("occurrence"));
                if one.is_none() && p.get("all").and_then(Value::as_bool) != Some(true) {
                    return Some(Err(tl!("Say which reminder (`event` and `occurrence`), or `all`").to_string()));
                }
                Ok(json!({"dismissed": reminders::dismiss(self, one)}))
            }
            "ui.snoozeReminders" => {
                let Some(minutes) = p.get("minutes").and_then(Value::as_u64).filter(|m| (1..=10_080).contains(m)) else {
                    return Some(Err(tl!("`minutes` is 1 to 10080").to_string()));
                };
                let one = mailcraft_engine::p::u64(p, "event").zip(s("occurrence"));
                Ok(json!({"snoozed": reminders::snooze(self, one, minutes), "minutes": minutes}))
            }
            "ui.keepOffline" => self.keep_offline(p),
            "ui.connectMicrosoft" => {
                let account = mailcraft_engine::p::u64(p, "account")
                    .or_else(|| {
                        self.session
                            .mailbox
                            .accounts
                            .iter()
                            .find(|a| a.oauth.as_ref().is_some_and(|o| o.provider == mailcraft_model::OAuthProvider::Microsoft))
                            .map(|a| a.id)
                    })
                    .and_then(|id| self.session.mailbox.account(id).cloned());
                let Some(account) = account else { return Some(Err(tl!("No account signs in with Microsoft").to_string())) };
                let Some(oauth) = account.oauth.clone().filter(|o| o.provider == mailcraft_model::OAuthProvider::Microsoft) else {
                    return Some(Err(tl!("This account doesn't sign in with Microsoft").to_string()));
                };
                self.begin_sign_in(account.id, oauth, &account.email, String::new(), false, true)
                    .map(|()| json!({"pending": "signIn", "account": account.id}))
            }
            "ui.automaticRepliesSignIn" => {
                let Some(account) = mailcraft_engine::p::u64(p, "account") else { return Some(Err(tl!("`account` is required").to_string())) };
                if let Err(e) = mailcraft_engine::cmd::auto_replies::can_reply(&self.session.mailbox, account) {
                    return Some(Err(e.to_string()));
                }
                self.auto_replies_sign_in(account)
            }
            // (One page for everything an older sign-in lacks: the older ids ask for all of it too,
            // for the account a shared mailbox is opened through.)
            "ui.allowSync" | "ui.allowTasks" | "ui.allowRules" | "ui.allowAutomaticReplies" | "ui.allowSharedSend" | "ui.allowSharedCalendars" => {
                if p.get("confirmed").and_then(Value::as_bool) != Some(true) {
                    return Some(Err(tl!("Say that this is meant with \"confirmed\": true.").to_string()));
                }
                let Some(account) = mailcraft_engine::p::u64(p, "account") else { return Some(Err(tl!("`account` is required").to_string())) };
                let account = self.session.mailbox.owner_of(account).map_or(account, |owner| owner.id);
                if p.get("decline").and_then(Value::as_bool) == Some(true) {
                    return Some(self.decline_sync(account));
                }
<<<<<<< HEAD
                let Some(account) = p.get("account").and_then(Value::as_u64) else { return Some(Err(tl!("`account` is required").to_string())) };
                self.begin_tasks_sign_in(account)
            }
            "ui.connectGoogleTasks" => {
                if p.get("confirmed").and_then(Value::as_bool) != Some(true) {
                    return Some(Err(tl!("Say that this is meant with \"confirmed\": true.").to_string()));
                }
                let Some(account) = p.get("account").and_then(Value::as_u64) else { return Some(Err(tl!("`account` is required").to_string())) };
                self.begin_google_tasks_sign_in(account)
            }
            "ui.connectGoogleKeep" => {
                let Some(account) = p.get("account").and_then(Value::as_u64) else { return Some(Err(tl!("`account` is required").to_string())) };
                self.begin_google_keep(account)
            }
            "ui.disconnectGoogleKeep" => {
                let Some(account) = p.get("account").and_then(Value::as_u64) else { return Some(Err(tl!("`account` is required").to_string())) };
                self.disconnect_google_keep(account);
                Ok(json!({"account": account, "disconnected": true}))
            }
            "ui.allowRules" => {
                if p.get("confirmed").and_then(Value::as_bool) != Some(true) {
                    return Some(Err(tl!("Say that this is meant with \"confirmed\": true.").to_string()));
=======
                let begun = self.begin_sync_sign_in(account);
                if begun.is_ok() {
                    self.shared_page_given.remove(&account);
>>>>>>> upstream/main
                }
                begun
            }
            "ui.moreResultsOnServer" => {
                if !self.enabled("ui.moreResultsOnServer") {
                    return Some(Err(tl!("More results on the server can't be asked for now").to_string()));
                }
                self.more_on_server();
                Ok(json!({"pending": "serverSearch"}))
            }
            "ui.cancelOpen" => {
                if !opening::cancel_ahead(self) {
                    return Some(Err(tl!("No mailbox is being opened").to_string()));
                }
                Ok(json!({"cancelled": true}))
            }
            "ui.cancelSync" => {
                // (A run that only goes up, left after the reads are over, is stopped too: it is no
                // read for the round to wait for, [`MailApp::syncing`], but it is work under way.)
                if !self.stoppable() {
                    return Some(Err(tl!("No Send/Receive is running").to_string()));
                }
                // (A message being downloaded for the owner, and no run: only that is stopped.)
                if !self.stoppable_run() {
                    self.pause_fetch();
                    return Some(Ok(json!({"cancelling": true})));
                }
                // The run stops at the next safe place; what it brought stays. The rest of a
                // round that was under way is called off with it.
                self.services.sync_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                self.stop_ews_extras();
                self.pause_fetch();
                self.session.driver.round.queue.clear();
                self.session.driver.round.inbox_queue.clear();
                // (Nor does what was done meanwhile start one as soon as it has stopped.)
                self.session.driver.round.run_had.clear();
                self.forget_retries_not_under_way();
                // (Nor does a run called off for something else go on after, nor a Send/Receive
                // that waited for the folder on screen to be read.)
                if let Some((_, _, called_off, _)) = self.sync_run.as_mut() {
                    *called_off = false;
                }
                self.folder_look_stopped();
                // (Send/Receive Progress: the accounts still to go are stopped with it.)
                let waiting: Vec<Id> = self
                    .session
                    .sync_progress
                    .accounts
                    .iter()
                    .filter(|r| r.state == mailcraft_engine::cmd::sync_progress::RunState::Waiting)
                    .map(|r| r.account)
                    .collect();
                for account in waiting {
                    self.session.sync_progress.end(account, true);
                }
                self.session.sync_status = tl!("Stopping…").to_string();
                Ok(json!({"cancelling": true}))
            }
            "ui.skipSync" => self.skip_sync(p),
            "ui.cancelSignIn" => match self.signing_in.take() {
                Some(s) => {
                    s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.session.sync_status = tl!("Sign-in cancelled").to_string();
                    // A renewal after a refused token that was called off: the next run may try
                    // again (its answer, which would have said so, is never read now, #1844 review).
                    self.token_retried.remove(&s.account);
                    // The one page for an older sign-in: what waited for it takes it as a no (not
                    // put again by itself), and a shared mailbox being added is taken off again
                    // with the reason, not left checking.
                    if s.sync {
                        self.sync_asking.remove(&s.account);
                        self.sync_not_now(s.account);
                        if let Some(shared) = s.shared.filter(|shared| self.shared_checking.contains(shared)) {
                            self.finish_shared_check(shared, Err(tl!("Sign-in cancelled").to_string()));
                        }
                    }
                    Ok(json!({"cancelled": s.account}))
                }
                // (An administrator's approval that is waited for is called off the same way.)
                None => match self.cancel_admin_consent() {
                    Some(account) => {
                        self.session.sync_status = tl!("Sign-in cancelled").to_string();
                        Ok(json!({"cancelled": account}))
                    }
                    None => Err(tl!("Nobody is signing in").to_string()),
                },
            },
            "ui.open" => {
                files::open(self, "mailbox");
                Ok(json!({"pending": "open"}))
            }
            "ui.import" => {
                files::open(self, "import");
                Ok(json!({"pending": "import"}))
            }
            "ui.attach" => {
                if self.session.compose.is_none() {
                    return Some(Err("no message is being written".into()));
                }
                files::open(self, "attach");
                Ok(json!({"pending": "attach"}))
            }
            "ui.toggleFolder" => {
                let Some(id) = mailcraft_engine::p::u64(p, "id") else { return Some(Err("missing `id`".into())) };
                match self.ui.collapsed_folders.iter().position(|x| *x == id) {
                    Some(i) => {
                        self.ui.collapsed_folders.remove(i);
                    }
                    None => self.ui.collapsed_folders.push(id),
                }
                Ok(json!({"collapsed": self.ui.collapsed_folders.contains(&id)}))
            }
            _ => {
                return windows::ui_command(self, id, p)
                    .or_else(|| reading::remote::ui_command(self, id, p))
                    .or_else(|| calendar_view::ui_command(self, id, p))
                    .or_else(|| meeting_dialogs::ui_command(self, id, p))
                    .or_else(|| (id == "ui.endMicrosoftSessions").then(|| self.end_microsoft_sessions()))
                    .or_else(|| categories_on_server::ui_command(self, id, p))
                    .or_else(|| dav_settings::ui_command(self, id, p))
                    .or_else(|| favorites_sync::ui_command(self, id, p))
                    .or_else(|| approval::ui_command(self, id, p))
                    .or_else(|| graph_switch::ui_command(self, id, p))
                    .or_else(|| updates::ui_command(self, id, p))
                    .or_else(|| attachment_open::ui_command(self, id, p))
                    .or_else(|| nav::ui_command(self, id, p))
                    .or_else(|| report_problem::ui_command(self, id, p))
                    .or_else(|| sender_images::ui_command(self, id, p))
                    .or_else(|| organisation::ui_command(self, id, p));
            }
        })
    }

    /// The name a secret is kept under in the system's credential store: its kind (`password` or
    /// `refresh`), the account's address and the servers it goes to, so that an account that
    /// names other servers (a mailbox from a file, a changed setting) is not given the secret.
    /// A Microsoft account kept in step through Graph goes to Microsoft alone: its sign-in page
    /// and Graph are fixed (a shared mailbox is such an account too; one of another kind that a
    /// file calls shared is not, and gets the name of its servers, never the owner's token).
    /// The one place this name is made.
    /// An IMAP account's own password and sign-in are bound to the name it signs in with too: what
    /// was kept for one user is never found for another.
    pub(crate) fn secret_key(kind: &str, a: &mailcraft_model::Account) -> String {
        mailcraft_host::secrets::user_secret_key(kind, a)
    }

    /// Whether a pending sign-in still belongs to the saved account. The storage key binds
    /// its address and endpoints; login, transport security, ownership and OAuth registration
    /// also belong to its credential identity. Names, signatures and download preferences do not.
    fn same_sign_in_identity(before: &mailcraft_model::Account, after: &mailcraft_model::Account) -> bool {
        mailcraft_host::job_sign_in::same_sign_in_identity(before, after)
    }

    /// Stop only this account's pending sign-in and remove its waiting text.
    fn cancel_pending_sign_in(&mut self, account: Id) {
        if self.signing_in.as_ref().is_some_and(|pending| pending.account == account)
            && let Some(pending) = self.signing_in.take()
        {
            pending.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            self.session.sync_status.clear();
            self.token_retried.remove(&account);
        }
    }

    /// Every name the account's secret of this kind may be kept under: its own, the one from
    /// before an IMAP account's user name was part of it, the one from
    /// before a pin was part of an Exchange server account's name, and the one from before
    /// secrets were bound to servers. That last one holds the address alone, so it may be the
    /// owner's own sign-in: it isn't this account's when it signs in with an own provider, or is
    /// in a mailbox that isn't the owner's (GHSA-pcvw-p8q8-7gc3). For forgetting, never for reading.
    pub(crate) fn secret_keys_of(&self, kind: &str, a: &mailcraft_model::Account) -> Vec<String> {
        let mut keys = vec![Self::secret_key(kind, a)];
        // (And the one from before the user's name was part of an IMAP account's.)
        keys.extend(mailcraft_host::secrets::nameless_secret_key(kind, a));
        if self.opened_own_mailbox() && !a.signs_in_with_own_provider() {
            keys.push(Self::legacy_secret_key(kind, &a.email));
        }
        if let Some(e) = a.ews.as_ref().filter(|e| !e.trusted.trim().is_empty()) {
            let unpinned = mailcraft_model::Account { ews: Some(mailcraft_model::EwsServer { trusted: String::new(), ..e.clone() }), ..a.clone() };
            keys.push(Self::secret_key(kind, &unpinned));
        }
        keys
    }

    /// The name an account's password for one DAV origin is kept under in the credential store:
    /// its address, the origin, the user name and the pinned certificate. The one place this name
    /// is made. `None` when the account has no DAV settings or `origin` is none.
    pub(crate) fn dav_secret_key(a: &mailcraft_model::Account, origin: &str) -> Option<String> {
        mailcraft_host::secrets::dav_secret_key(a, origin)
    }

    /// Every name the account's DAV passwords are kept under, one for each origin its settings
    /// name. For forgetting, never for reading.
    pub(crate) fn dav_secret_keys(a: &mailcraft_model::Account) -> Vec<String> {
        mailcraft_host::secrets::dav_secret_keys(a)
    }

    /// The names of the passwords the servers have of their own now: what a read of the store
    /// brings under any other name is from before the owner turned that off, and isn't taken in.
    pub(crate) fn dav_own_secret_keys(&self) -> std::collections::HashSet<String> {
        self.session.mailbox.accounts.iter().filter(|a| a.dav_own_password()).flat_map(Self::dav_secret_keys).collect()
    }

    /// What was kept for a calendar and contacts server that changed (another home, user name or
    /// certificate, or one gone) is not given to the new: the passwords of the origins the
    /// account's settings no longer name under the same terms are forgotten, in memory and in the
    /// credential store, and the owner is asked again. `before` is the account as it was.
    pub(crate) fn drop_changed_dav_secrets(&mut self, before: &mailcraft_model::Account) {
        use std::collections::HashSet;
        let now: HashSet<String> = self.session.mailbox.account(before.id).map(Self::dav_secret_keys).unwrap_or_default().into_iter().collect();
        // (A password stays only where the name it was held under is still a name the settings
        // give: the same origin, user name and pin.)
        let kept = |origin: &str| Self::dav_secret_key(before, origin).is_some_and(|key| now.contains(&key));
        self.dav_passwords.retain(|(id, origin), _| *id != before.id || kept(origin));
        let stale: Vec<String> = Self::dav_secret_keys(before).into_iter().filter(|key| !now.contains(key)).collect();
        // (The copy in memory goes at once. The entry in the store is removed, and asked after,
        // on a thread of its own, since a locked store waits for its owner; the name stays noted
        // until that says the entry is gone, so that Remove all data and the next try find it.)
        for key in &stale {
            self.secret_cache.remove(key);
        }
        self.forget_dav_entries(stale);
    }

    /// Remove these entries from the credential store on threads of its own, and note the ones
    /// the store confirms gone ([`poll_dav_forgetting`](Self::poll_dav_forgetting)). Past the
    /// threads that may run at once the names wait in a queue, still noted.
    fn forget_dav_entries(&mut self, keys: Vec<String>) {
        /// Longest the queue of names waiting for a thread may be: past it a name stays noted,
        /// for a later try.
        const QUEUED: usize = 10_000;
        if self.services.secrets.is_none() {
            return;
        }
        // (A read of the store under way brought these from before the forget: not taken in.)
        if self.dav.secrets.is_reading() {
            self.dav.secrets.forgotten.extend(keys.iter().cloned());
        }
        let room = QUEUED.saturating_sub(self.dav_forget_queue.len());
        self.dav_forget_queue.extend(keys.into_iter().take(room));
        self.dispatch_dav_forgetting();
    }

    /// Remove from the credential store the remembered passwords a server refused, under these
    /// names, so that a later start doesn't send them again ([`Self::forget_dav_entries`]).
    pub(crate) fn forget_refused_dav_entries(&mut self, keys: Vec<String>) {
        if keys.is_empty() || self.services.secrets.is_none() {
            return;
        }
        self.dav_forget_refused.extend(keys.iter().cloned());
        self.forget_dav_entries(keys);
    }

    /// Start threads for the names waiting, while fewer than [`Self::DAV_FORGETTERS`] are under way.
    fn dispatch_dav_forgetting(&mut self) {
        /// Most names one thread takes.
        const BATCH: usize = 64;
        let Some(store) = self.services.secrets.clone() else { return };
        while !self.dav_forget_queue.is_empty() && self.dav_forgetting.len() < Self::DAV_FORGETTERS {
            let mut keys: Vec<String> = self.dav_forget_queue.drain(..BATCH.min(self.dav_forget_queue.len())).collect();
            // A name the settings give again, or a password is held under, since it was queued is
            // not forgotten: it stays noted, and is never removed from the store.
            // (A refused one goes all the same: the settings give its name, but what is under it
            // is no good.)
            let in_use = self.dav_keys_in_use();
            keys.retain(|key| !in_use.contains(key) || self.dav_forget_refused.contains(key));
            if keys.is_empty() {
                continue;
            }
            let (send, receive) = std::sync::mpsc::channel();
            let store = store.clone();
            let started = keys.clone();
            let retry = keys.clone();
            let job = std::thread::Builder::new().name("dav-forget".into()).spawn(move || {
                // (Each by itself, so that every one is tried: nothing queues a name again.)
                let run = Forgetting::start(&*store, keys.first());
                let (mut confirmed, mut trouble) = (Vec::new(), None);
                for key in keys {
                    let (left, said) = run.forget(vec![key.clone()]);
                    trouble = trouble.or(said);
                    if left.names.is_empty() {
                        confirmed.push(key);
                    }
                }
                let _ = send.send((confirmed, trouble));
            });
            match job {
                Ok(_) => {
                    for key in &started {
                        self.dav_forget_refused.remove(key);
                    }
                    self.dav_forgetting.push((receive, started));
                }
                Err(e) => {
                    // (Put back, refused marks and all: tried again when a thread can be had.)
                    log::warn!("couldn't start forgetting a credential: {e}");
                    self.dav_forget_queue.splice(0..0, retry);
                    return;
                }
            }
        }
    }

    /// The names calendar and contacts passwords are kept under now: those the accounts' settings
    /// give, and those a password in memory is held under.
    fn dav_keys_in_use(&self) -> std::collections::HashSet<String> {
        let mut in_use: std::collections::HashSet<String> = self.session.mailbox.accounts.iter().flat_map(Self::dav_secret_keys).collect();
        for (account, origin) in self.dav_passwords.keys() {
            in_use.extend(self.session.mailbox.account(*account).and_then(|a| Self::dav_secret_key(a, origin)));
        }
        in_use
    }

    /// Whether the entry under `key` is waiting to be removed from the credential store, or is
    /// being removed. **Every write of a calendar and contacts password to the store, or into
    /// [`MailApp::dav_passwords`], must ask this first** ([`MailApp::hold_dav_password`] does): a write for a name with a forget pending would be removed
    /// along with the old password, so it waits until the forget has completed
    /// ([`poll_dav_forgetting`](Self::poll_dav_forgetting)), or is queued again then.
    pub(crate) fn dav_forget_pending(&self, key: &str) -> bool {
        self.dav_forget_queue.iter().any(|k| k == key) || self.dav_forgetting.iter().any(|(_, keys)| keys.iter().any(|k| k == key))
    }

    /// Most threads forgetting calendar and contacts passwords at once.
    const DAV_FORGETTERS: usize = 16;

    /// Once a frame: take in what the threads forgetting calendar and contacts passwords found,
    /// and start the ones that were waiting for a thread.
    pub(crate) fn poll_dav_forgetting(&mut self) {
        let mut waiting = Vec::new();
        for (receive, started) in std::mem::take(&mut self.dav_forgetting) {
            match receive.try_recv() {
                Ok((confirmed, trouble)) => {
                    // A name the settings give again, or that a password is held under now
                    // (they were put back while the store was asked), is in use: it stays
                    // noted, for Remove all data.
                    let in_use = self.dav_keys_in_use();
                    self.ui.remembered_keys.retain(|key| !confirmed.contains(key) || in_use.contains(key));
                    let left: Vec<String> = started.into_iter().filter(|key| !confirmed.contains(key)).collect();
                    self.say_what_stayed(&left, trouble);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => waiting.push((receive, started)),
                // (The thread ended without an answer: the names stay noted.)
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.dav_forgetting = waiting;
        self.dispatch_dav_forgetting();
    }

    /// The name secrets were kept under before they were bound to servers.
    pub(crate) fn legacy_secret_key(kind: &str, address: &str) -> String {
        format!("{kind}:{}", address.trim().to_ascii_lowercase())
    }

    /// The account in this mailbox with this address; none when two or more have it (a mailbox
    /// from a file may), since then the address doesn't say which (AU3-03). (For tests: secrets
    /// are read and written by the account itself, never found by an address.)
    #[cfg(test)]
    pub(crate) fn account_at(&self, address: &str) -> Option<&mailcraft_model::Account> {
        let address = address.trim();
        let mut with = self.session.mailbox.accounts.iter().filter(|a| a.email.trim().eq_ignore_ascii_case(address));
        let first = with.next()?;
        with.next().is_none().then_some(first)
    }

    /// Whether two or more accounts of the open mailbox that connect to servers have the same
    /// address. A mailbox like that is opened, and nothing is read from the credential store for
    /// it until the owner has seen in Confirm Servers where each of them connects (AU3-03).
    /// (A shared mailbox keeps no secret of its own: its owner's sign-in reads it.)
    pub(crate) fn has_shared_address(&self) -> bool {
        self.session.mailbox.accounts.iter().any(|a| self.address_shared(&a.email))
    }

    /// Whether two or more accounts that keep secrets of their own have this address.
    pub(crate) fn address_shared(&self, address: &str) -> bool {
        let address = address.trim();
        self.session
            .mailbox
            .accounts
            .iter()
            // (An online archive has its owner's address and sign-in, and nothing of its own, #1818.)
            .filter(|a| a.kind.has_server() && a.shared_of.is_none() && a.archive_of.is_none() && a.email.trim().eq_ignore_ascii_case(address))
            .nth(1)
            .is_some()
    }

    /// What the owner had the operating system remember (`password` or `refresh`) for the
    /// account `account` of this mailbox, with the servers it has now: that account's own, never
    /// one found by its address (another may have it too, with other servers, AU3-03).
<<<<<<< HEAD
    fn remembered(&self, kind: &str, account: Id) -> Option<String> {
        if !matches!(kind, "password" | "refresh" | task_sync::GOOGLE_TASKS_SECRET | keep_sync::KEEP_SECRET)
            || !self.ui.remember_sign_in
            || self.unconfirmed
        {
=======
    fn remembered(&self, kind: &str, account: Id) -> Option<mailcraft_model::secret::Secret> {
        if !matches!(kind, "password" | "refresh" | "smtp" | mailcraft_host::secrets::OAUTH_CLIENT) || !self.ui.remember_sign_in || self.unconfirmed {
>>>>>>> upstream/main
            return None;
        }
        let a = self.session.mailbox.account(account)?;
        // (What the background read brought, never the store itself: it may be locked, and then
        // asking blocks until the owner answers.)
        self.secret_cache.get(&Self::secret_key(kind, a)).cloned()
    }

    /// Have the operating system remember a secret for the account `account`, when the owner
    /// wants that: under that account's own name.
    fn remember(&mut self, kind: &str, account: Id, secret: &str) {
<<<<<<< HEAD
        if !matches!(kind, "password" | "refresh" | task_sync::GOOGLE_TASKS_SECRET | keep_sync::KEEP_SECRET)
=======
        // (The client secret too: without it a confidential client's refresh fails after a
        // restart, though the sign-in it renews worked.)
        if !matches!(kind, "password" | "refresh" | "smtp" | mailcraft_host::secrets::OAUTH_CLIENT)
>>>>>>> upstream/main
            || !self.ui.remember_sign_in
            || secret.is_empty()
            || self.data_removed
            || self.unconfirmed
        {
            return;
        }
        let Some(account) = self.session.mailbox.account(account) else { return };
        // (A JMAP account's secret is held in memory alone, M6: whatever asks, it is never kept.)
        if account.kind == mailcraft_model::AccountKind::Jmap {
            return;
        }
        let id = account.id;
        let key = Self::secret_key(kind, account);
        let old = mailcraft_host::secrets::nameless_secret_key(kind, account);
        let Some(store) = self.services.secrets.clone() else { return };
        // (A name as long as a file likes is no name to keep a secret by, or to note.)
        let kept = if key.len() > MAX_SECRET_NAME { Err(SecretError::TooLong) } else { store.set(&key, secret) };
        match kept {
            Ok(()) => {
                self.secret_cache.insert(key.clone(), secret.into());
                if self.secret_read.is_some() {
                    self.read_forgotten.insert(key.clone(), Overtaken::Written);
                }
                self.index_secret_key(key);
                // (What an earlier version kept is the older one from here on.)
                if let Some(old) = old
                    && self.end_old_names([old.clone()])
                    && store.remove(&old).is_ok()
                {
                    self.ui.remembered_keys.retain(|key| *key != old);
                }
            }
            Err(_) => {
                // A store error can echo its input; never put it in diagnostics. A partial
                // store write must not leave a credential that appears successfully saved.
                log::warn!("couldn't keep a sign-in in the operating system's credential store");
                store.delete(&key);
                self.secret_cache.remove(&key);
                // The sign-in is still good for this session: kept in memory, as it is when the
                // owner doesn't let MailCraft remember it, so Send/Receive goes on by itself
                // (#2328). The new refresh token, not the one the store had: that may be spent.
                if kind == "refresh" {
                    self.tokens.entry(id).or_default().refresh = secret.into();
                }
            }
        }
    }

    /// Note the name of an entry put in the credential store (the name alone, in `ui.json`).
    fn index_secret_key(&mut self, key: String) {
        // (A bound: a mailbox's accounts are few, and a file can't make this list grow.)
        if self.ui.remembered_keys.len() < 1000 && !self.ui.remembered_keys.contains(&key) {
            self.ui.remembered_keys.push(key);
        }
    }

    /// Delete every entry MailCraft put in the credential store: those noted in `remembered_keys`
    /// (whichever mailbox they were for), those of this mailbox's accounts, and the old names.
    /// Gives the noted names of the ones that may still be there afterwards.
    pub(crate) fn forget_every_secret(&mut self) -> Vec<String> {
        // (Without a store nothing is asked, so no name goes.)
        let Some(store) = self.services.secrets.clone() else { return Vec::new() };
        self.check_secret_store();
        let keys = self.secret_keys_to_forget();
        let (left, trouble) = Forgetting::start(&*store, keys.first()).forget(keys);
        let left = self.secrets_forgotten(left);
        match trouble {
            Some(trouble) => self.note_secret_trouble(trouble),
            // (The store works: what it said before is over.)
            None => self.secrets_trouble = None,
        }
        left
    }

    /// Remembering is off: every entry goes, and the owner is told when some may have stayed. Run
    /// again by the button beside that notice; never by itself, since a sign-in the owner has
    /// remembered again meanwhile would go too (#3186).
    pub(crate) fn stop_remembering(&mut self) {
        self.forget_every_secret();
        if let Some(said) = self.kept_notice() {
            self.status(said);
        }
    }

    /// What the owner is told, in the status bar and File › Options, while remembering is off and
    /// entries of the credential store aren't known to be gone.
    pub(crate) fn kept_notice(&self) -> Option<&'static str> {
        (!self.ui.remember_sign_in && !self.ui.remembered_keys.is_empty()).then(|| {
            tl!(
                "Some remembered sign-ins may still be in the system's credential store. Unlock it if it is locked, then press Remove Sign-ins in File › Options."
            )
        })
    }

    /// The names [`Self::forget_every_secret`] deletes, with what the window keeps about them
    /// taken (the work on the store itself is [`delete_and_check`], which may go on another thread).
    pub(crate) fn secret_keys_to_forget(&mut self) -> Vec<String> {
        let mut keys: Vec<String> = std::mem::take(&mut self.ui.remembered_keys);
        self.secrets_noted = keys.clone();
        for a in &self.session.mailbox.accounts {
            for kind in ["password", "refresh", "smtp", mailcraft_host::secrets::OAUTH_CLIENT] {
                keys.extend(self.secret_keys_of(kind, a));
                keys.push(Self::legacy_secret_key(kind, &a.email));
            }
            keys.extend(Self::dav_secret_keys(a));
        }
        // (The subscribed calendars' addresses too: their names may have been given up.)
        let subscribed = self.session.mailbox.calendars.iter().filter_map(|c| Some(c.subscription.as_ref()?.secret_name(c.id)));
        keys.extend(subscribed.take(mailcraft_model::subscription::MAX_SUBSCRIBED));
        // (In this order: the names a try before this one failed at are last.)
        let mut seen = std::collections::HashSet::new();
        keys.retain(|key| seen.insert(key.clone()));
        // (Those 0.19 made, by this mailbox's accounts and by others'.)
        self.end_old_names(keys.iter().filter(|key| key.contains("|imap=") && !key.contains("|user=")).cloned());
        // A read of the store under way brought these from before the forget: not taken in, as
        // `forget_dav_entries` has it.
        if self.dav.secrets.is_reading() {
            self.dav.secrets.forgotten.extend(keys.iter().cloned());
        }
        self.read_overtaken(&keys, Overtaken::Asked);
        keys
    }

    /// Stop Tracking: the names of what may still be in the store are given up, and a read of it
    /// under way brings none back.
    pub(crate) fn give_up_names(&mut self) -> Result<Value, String> {
        if self.ui.remember_sign_in {
            return Err(tl!("Turn remembering off first").to_string());
        }
        let names = std::mem::take(&mut self.ui.remembered_keys);
        self.read_forgotten.values_mut().for_each(|became| *became = Overtaken::Gone);
        self.read_overtaken(&names, Overtaken::Gone);
        self.status(names_forgotten());
        Ok(json!({"value": false}))
    }

    /// What `became` of `keys` in a forget: a read of the store under way brings them from before
    /// it ([`Self::poll_secret_read`]).
    fn read_overtaken<'k>(&mut self, keys: impl IntoIterator<Item = &'k String>, became: Overtaken) {
        if self.secret_read.is_some() {
            for key in keys {
                let known = self.read_forgotten.entry(key.clone()).or_insert(became);
                if *known != Overtaken::Gone {
                    *known = became;
                }
            }
        }
    }

    /// Note what is left once the entries were deleted, and give it to tell the owner of: the names
    /// noted before and not shown to be gone, and the guessed ones that are there. Of the other
    /// guessed ones nothing says there is an entry.
    pub(crate) fn secrets_forgotten(&mut self, left: Stayed) -> Vec<String> {
        let Stayed { names: mut left, there } = left;
        self.read_overtaken(&left, Overtaken::Stayed);
        self.read_forgotten.values_mut().filter(|became| **became == Overtaken::Asked).for_each(|became| *became = Overtaken::Gone);
        let noted = std::mem::take(&mut self.secrets_noted);
        left.retain(|key| noted.contains(key) || there.contains(key));
        self.ui.remembered_keys = left.clone();
        // The addresses of subscribed calendars already read stay in memory for the session (the
        // owner turned remembering off, not the calendars): they are off the store, not off the window.
        self.keep_read_subscription_addresses();
        self.secret_cache.clear();
        left
    }

    /// Tell the owner, once a session, when the system's credential store can't be used, so that
    /// being asked again at the next start is no surprise.
    pub(crate) fn check_secret_store(&mut self) {
        // While MailCraft's data is removed the thread that asks the store hears what it says of itself
        // (it goes in the report); taking it here would let the removal end with nothing said.
        if self.data_removal.is_some() {
            return;
        }
        if let Some(trouble) = self.services.secrets.as_ref().and_then(|store| store.take_trouble()) {
            self.note_secret_trouble(trouble);
        }
    }

    fn note_secret_trouble(&mut self, trouble: StoreTrouble) {
        if self.secrets_trouble.is_none() {
            self.secrets_trouble = Some(trouble);
            self.status(store_trouble_notice(trouble));
        }
    }

    /// Drop everything the operating system remembers for this account as it is, and under the
    /// name from before secrets were bound to servers; and the names of the entries that went
    /// from `remembered_keys`, so that the settings don't name the account any more (#325). A
    /// name whose entry is still there stays, for the full removal to try again; so does every
    /// name when the store couldn't be used (locked, or not answering), which says nothing then.
    pub(crate) fn forget_account_secrets(&mut self, a: &mailcraft_model::Account) {
<<<<<<< HEAD
        let Some(store) = &self.services.secrets else { return };
        let mut gone = Vec::new();
        for kind in ["password", "refresh", task_sync::GOOGLE_TASKS_SECRET, keep_sync::KEEP_SECRET] {
            for key in Self::secret_keys_of(kind, a) {
                store.delete(&key);
                if store.get(&key).is_none() {
                    gone.push(key);
                }
            }
        }
        for key in &gone {
            self.secret_cache.remove(key);
        }
        // (Taken here, the owner hears of it as `check_secret_store` would have said it.)
        match store.take_trouble() {
            Some(trouble) => self.note_secret_trouble(trouble),
            None => self.ui.remembered_keys.retain(|key| !gone.contains(key)),
        }
    }

    /// Forget only this account's rejected refresh grant, including the in-memory cache.
    fn forget_account_refresh(&mut self, account: &mailcraft_model::Account) {
        self.forget_account_secret("refresh", account);
    }

    /// Forget only this account's secret of this kind, including the in-memory cache.
    fn forget_account_secret(&mut self, kind: &str, account: &mailcraft_model::Account) {
        let keys = Self::secret_keys_of(kind, account);
        for key in &keys {
=======
        self.forget_secrets(a, &["password", "refresh", "smtp", mailcraft_host::secrets::OAUTH_CLIENT], true);
    }

    /// Drop what is remembered of these `kinds` for the account as it is, and, `with_dav`, its
    /// calendar and contacts server's passwords; and what is noted of these for its address and is
    /// under no name an account here has now: what it had before, which the store didn't let go of.
    /// (That only in the owner's own mailbox: a file's account may have the address of the owner's,
    /// whose sign-ins at other servers are none of its business.)
    fn forget_secrets(&mut self, a: &mailcraft_model::Account, kinds: &[&str], with_dav: bool) {
        self.end_old_names(kinds.iter().filter_map(|kind| mailcraft_host::secrets::nameless_secret_key(kind, a)));
        let dav = if with_dav { Self::dav_secret_keys(a) } else { Vec::new() };
        // A read of the store under way brought these from before the forget: not taken in, as
        // `forget_dav_entries` has it (an Undo of the removal would otherwise bring them back).
        if self.dav.secrets.is_reading() {
            self.dav.secrets.forgotten.extend(dav.iter().cloned());
        }
        let mut named = kinds.iter().flat_map(|kind| self.secret_keys_of(kind, a)).chain(dav).collect::<Vec<_>>();
        let accounts = &self.session.mailbox.accounts;
        // (With what 0.19 kept for the others, which may not have been looked for yet.)
        let names = |b: &mailcraft_model::Account| {
            let of = |kind: &&str| [Some(Self::secret_key(kind, b)), mailcraft_host::secrets::nameless_secret_key(kind, b)];
            kinds.iter().flat_map(of).flatten().chain(Self::dav_secret_keys(b)).collect::<Vec<_>>()
        };
        let in_use: std::collections::HashSet<String> = accounts.iter().flat_map(names).collect();
        let address = a.email.trim().to_ascii_lowercase();
        let earlier = kinds.iter().copied().chain(with_dav.then_some(mailcraft_host::secrets::DAV_PASSWORD));
        let earlier: Vec<String> = earlier.map(|kind| format!("{kind}:{address}|")).collect();
        let own = self.opened_own_mailbox();
        let noted = self.ui.remembered_keys.iter().filter(|key| own && !in_use.contains(*key) && earlier.iter().any(|name| key.starts_with(name)));
        named.extend(noted.cloned());
        for key in &named {
>>>>>>> upstream/main
            self.secret_cache.remove(key);
        }
        self.forget_entries(named);
    }

    /// Delete these entries, and the names of those that went from `remembered_keys`; the owner is
    /// told when a noted one may have stayed.
    pub(crate) fn forget_entries(&mut self, mut keys: Vec<String>) {
        let Some(store) = self.services.secrets.clone() else { return };
        // (The noted ones first: a store that is shut is asked about one alone.)
        keys.sort_by_key(|key| !self.ui.remembered_keys.contains(key));
        let (left, trouble) = Forgetting::start(&*store, keys.first()).forget(keys.clone());
        let (stayed, gone): (Vec<_>, Vec<_>) = keys.iter().partition(|key| left.names.contains(key));
        self.read_overtaken(stayed, Overtaken::Stayed);
        self.read_overtaken(gone, Overtaken::Gone);
        self.ui.remembered_keys.retain(|key| !keys.contains(key) || left.names.contains(key));
        self.say_what_stayed(&left.names, trouble);
    }

    /// Say why the store couldn't be used, once a session, and when a noted one of `left` may stay.
    fn say_what_stayed(&mut self, left: &[String], trouble: Option<StoreTrouble>) {
        if let Some(trouble) = trouble {
            self.note_secret_trouble(trouble);
        }
        if left.iter().any(|key| self.ui.remembered_keys.contains(key)) {
            self.status(tl!("What was remembered may still be in the system's credential store, in entries named MailCraft."));
        }
    }

    /// The sign-in settings as the host should use them: an account that names no application id
    /// of its own takes this installation's.
    pub(crate) fn effective_oauth(&self, oauth: mailcraft_model::OAuth) -> mailcraft_model::OAuth {
        mailcraft_engine::sync_driver::effective_oauth(
            oauth,
            &mailcraft_engine::sync_driver::ClientIds {
                microsoft_chosen: &self.ui.microsoft_client_id,
                microsoft_built_in: &self.services.microsoft_client_id,
                google_chosen: &self.ui.google_client_id,
                google_built_in: &self.services.google_client_id,
            },
        )
    }

    /// The client secret of `account` (0 for the one being set up): [`Self::client_secret_for`]
    /// the account, or what was typed for the one being set up. For tests: the window asks with
    /// the account, or the settings, in hand.
    #[cfg(test)]
    pub(crate) fn client_secret_of(&self, account: Id) -> String {
        match self.session.mailbox.account(account) {
            Some(a) => self.client_secret_for(a),
            None => self.typed_client_secret(account, None),
        }
    }

    /// The client secret of the account `a` (one being removed, say), an account that signs in with
    /// an own identity provider: typed this session for its settings as they are, else what the
    /// credential store gave back under them; empty for none.
    pub(crate) fn client_secret_for(&self, a: &mailcraft_model::Account) -> String {
        let typed = self.typed_client_secret(a.id, a.oauth.as_ref());
        if !typed.is_empty() {
            return typed;
        }
        if !a.oauth.as_ref().is_some_and(|o| o.has_secret) {
            return String::new();
        }
        self.secret_cache.get(&Self::secret_key(mailcraft_host::secrets::OAUTH_CLIENT, a)).cloned().unwrap_or_default().to_string()
    }

    /// The client secret typed this session for `account`, when it was typed for `oauth` as it
    /// is (any, when `None`); else empty.
    fn typed_client_secret(&self, account: Id, oauth: Option<&mailcraft_model::OAuth>) -> String {
        match self.client_secrets.get(&account) {
            Some((bound, secret)) if oauth.is_none_or(|o| o.binding() == *bound) => secret.to_string(),
            _ => String::new(),
        }
    }

    /// Keep `secret`, typed for the account being set up with the settings `oauth`; an empty one
    /// forgets any (#1844 review: a secret typed for one provider never goes to another).
    pub(crate) fn set_setup_client_secret(&mut self, oauth: &mailcraft_model::OAuth, secret: &str) {
        if secret.is_empty() {
            self.client_secrets.remove(&0);
        } else {
            self.client_secrets.insert(0, (oauth.binding(), secret.into()));
        }
    }

    /// Keep the client secret the owner typed for `account` (0 for the one being set up): in
    /// memory for the session, and in the credential store when sign-ins are remembered. An empty
    /// one forgets it.
    pub(crate) fn set_client_secret(&mut self, account: Id, secret: &str) {
        if secret.is_empty() {
            self.client_secrets.remove(&account);
            if let Some(a) = self.session.mailbox.account(account).cloned() {
                let keys = self.secret_keys_of(mailcraft_host::secrets::OAUTH_CLIENT, &a);
                for key in &keys {
                    self.secret_cache.remove(key);
                }
                if let Some(store) = &self.services.secrets {
                    for key in keys {
                        store.delete(&key);
                    }
                }
            }
            return;
        }
        let bound = self.session.mailbox.account(account).and_then(|a| a.oauth.as_ref()).map(mailcraft_model::OAuth::binding).unwrap_or_default();
        self.client_secrets.insert(account, (bound, secret.into()));
        if account != 0 {
            self.remember(mailcraft_host::secrets::OAUTH_CLIENT, account, secret);
        }
    }

    /// Forget, in the credential store, the client secret kept for `before` (the account as it was
    /// before its settings were saved) under names it no longer has: its own provider's settings
    /// changed, or it signs in otherwise now. A secret is kept under the settings it is for, so
    /// one under old settings would never be found again, only left behind (#1844 review).
    pub(crate) fn drop_stale_client_secret(&mut self, before: &mailcraft_model::Account) {
        if !before.oauth.as_ref().is_some_and(|o| o.provider == mailcraft_model::OAuthProvider::Custom && o.has_secret) {
            return;
        }
        let now = self.session.mailbox.account(before.id).map(|a| self.secret_keys_of(mailcraft_host::secrets::OAUTH_CLIENT, a)).unwrap_or_default();
        let stale: Vec<String> =
            self.secret_keys_of(mailcraft_host::secrets::OAUTH_CLIENT, before).into_iter().filter(|k| !now.contains(k)).collect();
        for key in &stale {
            self.secret_cache.remove(key);
        }
        if let Some(store) = &self.services.secrets {
            for key in stale {
                store.delete(&key);
            }
        }
    }

    /// Hand an own identity provider's refresh token for `gone`, an account being removed, to the
    /// host to give back (`Services::revoke_sign_in`), with its client secret. Nothing when it
    /// names nowhere to give it back, or there is none; nor for an account of a kind that never
    /// signs in with an own provider, whatever a mailbox file says of it: no such provider gave
    /// it a token, so none of its secrets is the provider's to have.
    fn revoke_own_sign_in(&mut self, gone: &mailcraft_model::Account) {
        if !gone.kind.may_sign_in_with_own_provider() {
            return;
        }
        let Some(oauth) = gone.oauth.clone().filter(|o| o.provider == mailcraft_model::OAuthProvider::Custom && !o.revoke.trim().is_empty()) else {
            return;
        };
        let kept = self.tokens.get(&gone.id).map(|t| t.refresh.clone()).filter(|r| !r.is_empty());
        let refresh = kept.or_else(|| self.secret_cache.get(&Self::secret_key("refresh", gone)).cloned()).unwrap_or_default();
        // (Read through `gone`: the account is no longer in the mailbox, #1844 review.)
        let secret = self.client_secret_for(gone);
        self.client_secrets.remove(&gone.id);
        if !oauth.may_give_back() {
            log::info!("a removed account's sign-in is forgotten here only");
        } else if let (false, Some(revoke)) = (refresh.is_empty(), self.services.revoke_sign_in.as_ref()) {
            revoke(oauth, secret, refresh.to_string());
        }
    }

    /// The host's Desktop registration value. UI preferences never supply or retain it.
    pub(crate) fn google_client_secret(&self) -> &str {
        &self.services.google_client_secret
    }

    pub(crate) fn google_registration_ready(&self) -> bool {
        let oauth = self.effective_oauth(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Google, ..Default::default() });
        let (id, secret) = (oauth.client_id.as_str(), self.google_client_secret());
        !id.is_empty()
            && id.len() <= 200
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            && !secret.is_empty()
            && secret.len() <= 512
            && secret.bytes().all(|b| b.is_ascii_graphic())
            && self.services.sign_in.is_some()
    }

    /// Hand a sign-in to the host. `account` is 0 while an account is being set up.
    fn begin_sign_in(
        &mut self,
        account: Id,
        oauth: mailcraft_model::OAuth,
        email: &str,
        refresh: String,
        quiet: bool,
        graph: bool,
    ) -> Result<(), String> {
        let mail_only = std::mem::take(&mut self.mail_only_next);
        let favorites = std::mem::take(&mut self.favorites_next) && graph;
<<<<<<< HEAD
        let shared = self.shared_next.take().filter(|_| graph);
        let shared_send = std::mem::take(&mut self.shared_send_next) && shared.is_some();
        // (Alone with `graph`: for the calendars opened by address; with a shared mailbox: for its.)
        let shared_calendars = std::mem::take(&mut self.shared_calendars_next) && graph;
        let tasks = std::mem::take(&mut self.tasks_next) && graph && shared.is_none();
        let rules = std::mem::take(&mut self.rules_next) && graph && shared.is_none() && !tasks;
        let replies = std::mem::take(&mut self.replies_next) && graph && shared.is_none() && !tasks && !rules;
        let google_tasks = std::mem::take(&mut self.google_tasks_next) && !graph && oauth.provider == mailcraft_model::OAuthProvider::Google;
=======
        let sync = std::mem::take(&mut self.sync_next) && graph;
        let shared = self.shared_next.take().filter(|_| sync);
>>>>>>> upstream/main
        if self.signing_in.is_some() || self.approving() {
            return Err(tl!("Finish signing in first (your browser is waiting)").to_string());
        }
        if self.offline() {
            return Err(crate::send_receive::said());
        }
        let Some(sign_in) = &self.services.sign_in else {
            return Err(tl!("This build can't sign in to this kind of account. Use the desktop app.").to_string());
        };
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let refresh_refused = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let browser = refresh.is_empty();
        // (A renewal the provider refuses goes on to its page when the owner asked for the run:
        // the words say so, so that a wait for the browser never looks like a renewal stuck.)
        let waiting = if browser {
            tl!("Sign in on the page that opened in your browser…")
        } else if quiet {
            tl!("Renewing the sign-in…")
        } else {
            tl!("Renewing the sign-in… If it can't be renewed, sign in on the page that opens in your browser.")
        };
        let client_secret = match oauth.provider {
            mailcraft_model::OAuthProvider::Google => self.google_client_secret().to_string(),
            mailcraft_model::OAuthProvider::Custom => match self.session.mailbox.account(account) {
                Some(a) => self.client_secret_for(a),
                // (The account being set up: typed for these very settings, or none.)
                None => self.typed_client_secret(account, Some(&oauth)),
            },
            mailcraft_model::OAuthProvider::Microsoft => String::new(),
        };
        // An own provider's client that has a secret, with none here: asking the provider without
        // it only brings back a refusal that blames the client id. Said as it is instead.
        if oauth.provider == mailcraft_model::OAuthProvider::Custom && oauth.has_secret && client_secret.is_empty() {
            if self.secret_read.is_some() {
                return Err(tl!("Waiting for the system's credential store…").to_string());
            }
            return Err(i18n::fmt(
                tl!("The client secret for {account} isn't stored on this computer: enter it again in Account Settings (File › Info)"),
                &[("account", email)],
            ));
        }
        let request = SignInRequest {
            account,
            oauth: self.effective_oauth(oauth),
            email: email.to_string(),
            refresh,
            refresh_refused: refresh_refused.clone(),
            client_secret,
            cancel: cancel.clone(),
            quiet,
            graph,
            mail_only,
            favorites,
            // An account kept in step through Graph needs its mail read and changed there too.
            mail_write: graph
                && (account == 0 || self.session.mailbox.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Microsoft)),
<<<<<<< HEAD
            shared: shared.is_some(),
            shared_send,
            shared_calendars,
            tasks,
            rules,
            replies,
            google_tasks,
=======
            sync,
>>>>>>> upstream/main
        };
        let snapshot = self.session.mailbox.account(account).cloned();
        let client = request.oauth.client_id.clone();
        let rx = sign_in(request);
        let opening = self.session.openings();
<<<<<<< HEAD
        self.signing_in = Some(SigningIn {
            graph,
            favorites,
            quiet,
            account,
            snapshot,
            shared,
            shared_send,
            shared_calendars,
            tasks,
            rules,
            replies,
            google_tasks,
            browser,
            opening,
            rx,
            cancel,
        });
=======
        self.signing_in =
            Some(SigningIn { graph, favorites, quiet, account, snapshot, shared, sync, browser, opening, client, rx, cancel, refresh_refused });
>>>>>>> upstream/main
        self.session.sync_status = waiting.to_string();
        Ok(())
    }

    /// Account setup: sign the owner in on the provider's page before the account exists. The
    /// answer is picked up with [`take_setup_sign_in`](Self::take_setup_sign_in).
    pub(crate) fn begin_setup_sign_in(&mut self, oauth: mailcraft_model::OAuth, email: &str, mail_only: bool) -> Result<(), String> {
        self.setup_sign_in = None;
        self.setup_client = None;
        self.mail_only_next = mail_only;
        // A Microsoft account is kept in step through Graph (R3): its sign-in is for Graph, with
        // its mail, rather than for IMAP and SMTP. (Unless the owner asked for mail only: that
        // is IMAP's until IMAP is turned off for Microsoft accounts.)
        let graph = oauth.provider == mailcraft_model::OAuthProvider::Microsoft && !mail_only;
        self.begin_sign_in(0, oauth, email, String::new(), false, graph)
    }

    /// Account setup: what the sign-in started with `begin_setup_sign_in` came to, once it has.
    pub(crate) fn take_setup_sign_in(&mut self) -> Option<Result<Tokens, String>> {
        self.setup_sign_in.take()
    }

    /// Account setup: the account exists now; keep what signing in brought back for it.
    pub(crate) fn adopt_tokens(&mut self, account: Id, tokens: Tokens) {
        let Some(saved) = self.session.mailbox.account(account) else { return };
        let saved_client = saved.oauth.clone().map(|o| self.effective_oauth(o).client_id).unwrap_or_default();
        // A newly authorized Google account must identify its owner. A refresh grant which
        // legitimately omits identity is handled by poll_sign_in, not by account setup.
        if saved.oauth.as_ref().is_some_and(|o| o.provider == mailcraft_model::OAuthProvider::Google) && tokens.email.trim().is_empty() {
            return;
        }
        if self.signed_in_as_other(account, &tokens) {
            return;
        }
        // The client secret typed while it was set up is the account's now, if it was typed for
        // the settings the account has: one typed for other settings (a provider given up on
        // since) goes nowhere (#1844 review).
        let settings = self
            .session
            .mailbox
            .account(account)
            .and_then(|a| a.oauth.as_ref())
            .filter(|o| o.provider == mailcraft_model::OAuthProvider::Custom)
            .map(mailcraft_model::OAuth::binding);
        if let Some((bound, secret)) = self.client_secrets.remove(&0)
            && settings.is_some_and(|settings| settings == bound)
        {
            self.set_client_secret(account, &secret);
        }
        self.remember("refresh", account, &tokens.refresh);
        self.note_directory(account, &tokens.tenant);
        let tenant = tokens.tenant.clone();
        self.tokens.insert(account, tokens);
        // The application its setup sign-in went through (#2633); without one seen, the one it
        // signs in through now.
        let client = match self.setup_client.take() {
            Some(client) => client,
            None => saved_client,
        };
        self.microsoft_signed_in_with(account, client, &tenant);
    }

    /// Whether tokens that came back for `account`, an account that exists, are somebody
    /// else's: the provider named who signed in, and that is neither the account's address nor
    /// its user name (#103). They are then not to be used or remembered, and the owner is told
    /// who to sign in as. Tokens that name nobody are the account's, as they always were.
    pub(crate) fn signed_in_as_other(&mut self, account: Id, tokens: &Tokens) -> bool {
        let Some(a) = self.session.mailbox.account(account) else { return false };
        if !mailcraft_engine::sync_driver::signed_in_as_other(a, tokens) {
            return false;
        }
        // (The sign-in's own progress words go: what is said now takes their place.)
        self.session.sync_status.clear();
        self.say_signed_in_as_other(account, tokens.email.trim());
        true
    }

    /// Tell the owner that a sign-in for `account` came back as `who`, somebody else, and who to
    /// sign in as instead: in the status bar, where any sign-in of somebody else's is said (#103).
    /// The words said come back, for the account's problems report too. (Said on screen; never
    /// written to the log, which names nobody.)
    pub(crate) fn say_signed_in_as_other(&mut self, account: Id, who: &str) -> String {
        let email = self.session.mailbox.account(account).map(|a| a.email.trim().to_string()).unwrap_or_default();
        let said = i18n::fmt(
            tl!("You signed in as {signedIn}, but this account is {account}. Sign in again as {account}."),
            &[("signedIn", &forms::kit::shown(who.trim(), 120)), ("account", &forms::kit::shown(&email, 120))],
        );
        // (The Send/Receive progress is left as it is: a background job's refusal is not its end.)
        self.status(said.clone());
        said
    }

    /// Account setup: the password that was just shown to work, for this session's Send/Receive
    /// (it is remembered for later runs once the server has let the first one in).
    pub(crate) fn adopt_password(&mut self, account: Id, password: String) {
        self.jmap_refused.remove(&account);
        self.ews_refused.remove(&account);
        self.type_password(account, false, password.into());
    }

    /// Account setup or settings: the outgoing server's own password (#1089), for this session's
    /// Send/Receive: remembered for later runs once the server has let it in.
    pub(crate) fn adopt_outgoing_password(&mut self, account: Id, password: String) {
        self.type_password(account, true, password.into());
    }

    /// The password `account`'s mail servers are shown for `by`: typed this session or remembered,
    /// and none while they may not be shown it ([`mailcraft_engine::Session::may_sign_in`], #2804).
    /// Whatever signs in to a mail server without the owner asking takes it from here.
    pub(crate) fn mail_password(&self, account: Id, by: SignInFor) -> Option<mailcraft_model::secret::Secret> {
        if !self.session.may_sign_in(account, by) {
            return None;
        }
        self.passwords.get(&account).cloned().or_else(|| self.remembered("password", account))
    }

    /// The owner typed a password for `account`'s incoming server, or its `outgoing` one's own. The
    /// one before it, which no server called wrong, is kept until a server takes this one (not for an
    /// Exchange or JMAP server's account, where nothing gives it back).
    fn type_password(&mut self, account: Id, outgoing: bool, password: mailcraft_model::secret::Secret) {
        let kind = if outgoing { "smtp" } else { "password" };
        let key = self.session.mailbox.account(account).map(|a| (Self::secret_key(kind, a), a.sign_in_server(outgoing))).unwrap_or_default();
        let held = if outgoing { &self.outgoing_passwords } else { &self.passwords };
        let before = held.get(&account).cloned().or_else(|| self.remembered(kind, account)).filter(|before| **before != *password);
        let waits = self.session.password_typed(account, outgoing);
        let known = self.older_passwords.get(&(account, outgoing)).is_some_and(|older| older.key == key);
        use mailcraft_model::AccountKind::{Exchange, Jmap};
        let gives_back = |a: &mailcraft_model::Account| !matches!(a.kind, Exchange | Jmap);
        if let Some(before) = before
            && !known
            && self.session.mailbox.account(account).is_some_and(gives_back)
        {
            self.older_passwords.insert((account, outgoing), OlderPassword { key, password: before, waits });
        }
        let held = if outgoing { &mut self.outgoing_passwords } else { &mut self.passwords };
        held.insert(account, password);
    }

    /// The password `wrong`, which a job of `account` went with, is wrong (its `outgoing` server's
    /// own): it is forgotten wherever it is still kept, and no other is. The one from before it,
    /// which no server called wrong, is the account's again.
    fn forget_wrong_password(&mut self, account: Id, outgoing: bool, wrong: &str) {
        let kind = if outgoing { "smtp" } else { "password" };
        let Some((key, server)) = self.session.mailbox.account(account).map(|a| (Self::secret_key(kind, a), a.sign_in_server(outgoing))) else {
            return;
        };
        if self.secret_cache.get(&key).is_none_or(|stored| **stored == *wrong) {
            // (It may have come from an old name, and not be written under the account's own.)
            let from_store = self.secret_cache.remove(&key).is_some();
            let old =
                self.session.mailbox.account(account).and_then(|a| mailcraft_host::secrets::nameless_secret_key(kind, a)).filter(|_| from_store);
            self.end_old_names(old.clone());
            if let Some(store) = &self.services.secrets {
                old.iter().chain([&key]).for_each(|name| store.delete(name));
            }
        }
        if self.older_passwords.get(&(account, outgoing)).is_some_and(|older| older.key != (key, server) || *older.password == *wrong) {
            self.older_passwords.remove(&(account, outgoing));
        }
        let held = if outgoing { &mut self.outgoing_passwords } else { &mut self.passwords };
        if held.get(&account).is_none_or(|held| **held != *wrong) {
            return;
        }
        held.remove(&account);
        if let Some(older) = self.older_passwords.remove(&(account, outgoing)) {
            held.insert(account, older.password);
            self.session.password_restored(account, outgoing, older.waits);
        }
    }

    /// Whether forgetting `used`, a password of `account` turned down as wrong, gives it back the one
    /// from before, which no server called wrong ([`Self::forget_wrong_password`]).
    fn gives_password_back(&self, account: Id, outgoing: bool, used: Option<&str>) -> bool {
        let kind = if outgoing { "smtp" } else { "password" };
        let Some(a) = self.session.mailbox.account(account) else { return false };
        let key = (Self::secret_key(kind, a), a.sign_in_server(outgoing));
        self.older_passwords.get(&(account, outgoing)).is_some_and(|older| older.key == key && Some(&*older.password) != used)
    }

    /// Whether mail of `account` can't go for want of its outgoing server's own password (#1089):
    /// nothing the incoming server lets in ends that.
    pub(crate) fn outgoing_password_wanting(&self, account: Id) -> bool {
        self.session.mailbox.account(account).is_some_and(|a| a.outgoing_own_sign_in)
            && !self.outgoing_passwords.contains_key(&account)
            && self.remembered("smtp", account).is_none()
    }

    /// A mail server turned the owner's own Send/Receive away without saying the password is wrong,
    /// which it may be (#2804): the owner is asked, for one account after the other, unless they are
    /// writing a message by now, whose text would go in the box. The status bar offers Sign In Again
    /// as long as the no holds. Called when nothing else is under way or open.
    fn ask_password_again(&mut self) -> bool {
        if self.session.composing_count() > 0 {
            self.password_ask_again = None;
        }
        let Some(asks) = &mut self.password_ask_again else { return false };
        let Some(account) = asks.pop_front() else { return false };
        self.open_password_question(account)
    }

    /// The box that asks for the password an unclear no of `account`'s servers may be about, if there
    /// is one.
    pub(crate) fn open_password_question(&mut self, account: Id) -> bool {
        let Some((outgoing, _)) = self.session.password_question(account) else { return false };
        let own = self.session.mailbox.account(account).is_some_and(|a| a.outgoing_own_sign_in);
        let dialog = dialogs::Dialog::open("password", self, &json!({"account": account, "outgoing": outgoing && own}));
        self.set_dialog(dialog);
        self.dialog.is_some()
    }

    /// The first account, in the folder pane's order, whose password an unclear no may be about, and
    /// its address: the status bar's Sign In Again is for it.
    pub(crate) fn password_to_ask(&self) -> Option<(Id, String)> {
        let asks = |a: &&mailcraft_model::Account| self.session.password_question(a.id).is_some();
        self.session.mailbox.accounts_in_order().into_iter().find(asks).map(|a| (a.id, a.email.clone()))
    }

    /// What keeps `account`'s mail from coming or going is said among its problems for as long as it
    /// does, whatever its runs do meanwhile, and after a restart too (#2804).
    fn say_sign_in_troubles(&mut self, account: Id) {
        // (The run told it in both languages, and it was noted in the mailbox's.)
        let lines = self.sync_problems.iter().find(|(a, ..)| *a == account).map(|(.., lines)| lines.as_slice()).unwrap_or_default();
        let known = |said: &String| lines.iter().any(|line| line.to_string() == *said || problem_line(line) == *said);
        let said: Vec<String> = self.session.sign_in_troubles(account).into_iter().filter(|said| !known(said)).collect();
        self.keep_sync_problems(account, &said);
    }

    /// Start a Send/Receive for an account (default: the first one with a server). Asks for the
    /// password the first time, or has the owner sign in on the provider's page; the answer is
    /// kept in memory until the app closes, and by the operating system when that is wanted.
    fn start_sync(&mut self, p: &Value) -> Result<Value, String> {
        // The owner's own Send/Receive reads the internet calendars again too (the one that starts by
        // itself leaves them to their own three hours).
        if p.get("quiet").and_then(Value::as_bool) != Some(true) {
            feed_sync::send_receive_asked(self);
        }
        self.drop_secrets_if_replaced();
        // What is typed is one account's: with none that can be read it is nobody's, and an account
        // that can't be read is never taken to mean all of them.
        let typed = ["password", "smtpPassword"].iter().any(|k| p.get(k).is_some_and(|v| !v.is_null()));
        let named = p.get("account").is_some_and(|v| !v.is_null());
        if (typed || named) && mailcraft_engine::p::id(p, "account").is_none() {
            return Err("`account` is an account's id: a whole number above 0".to_string());
        }
        // A mailbox from a file: the owner confirms where it connects to first.
        if self.unconfirmed {
            if p.get("quiet").and_then(Value::as_bool) == Some(true) {
                return Err(tl!("This mailbox was opened from a file: confirm its servers first").to_string());
            }
            return self.ask_to_confirm_servers();
        }
        if self.data_removed {
            return Err(tl!("MailCraft's data has been removed: nothing is sent or received").to_string());
        }
        // Work Offline: nothing goes to a server; what is sent waits in the Outbox.
        if self.offline() {
            return Err(crate::send_receive::said());
        }
        // The copy saved before a switch to Graph is of the mailbox as it is, and what a run brings
        // isn't in it ([`graph_switch`]).
        if self.graph_switch_copy.is_some() {
            return Err(tl!(graph_switch::COPY_FIRST).to_string());
        }
        // A short Graph authorization may be in flight. Report the actual job,
        // rather than describing it as a calendar update. Unrelated mail runs
        // can still proceed; an all-account round waits for the sign-in.
        if self.server_searching.renewing_account().is_some_and(|renewing| {
            mailcraft_engine::p::u64(p, "account")
                .is_none_or(|target| self.session.mailbox.owner_of(target).map_or(target, |owner| owner.id) == renewing)
        }) {
            return Err(tl!("Renewing the sign-in…").to_string());
        }
        // The Inbox checked by itself gives way to a run (#276), and so does the folder on screen
        // read by itself: the run starts the moment that read has stopped (#2367 review).
        self.give_up_inbox_check();
        if let Some(gave_way) = self.folder_look_gives_way(p) {
            return gave_way;
        }
        // (A run that only goes up and waits for its marks to be written holds the one send gate.)
        if self.run_under_way() || self.ews_extra_syncing() || self.send_gate.is_some() {
            return Err(tl!("Send/Receive is already running").to_string());
        }
        let cant_connect = || {
            tl!("This build can't connect to mail servers (a browser can't open mail connections). Use the desktop app, or bring mail in with File › Import.")
                .to_string()
        };
        if !self.services.can_sync() {
            return Err(cant_connect());
        }
        let quiet = p.get("quiet").and_then(Value::as_bool).unwrap_or(false);
        // Send/Receive the owner asked for is the time to ask the store again (it may have been
        // locked, or refused): the run goes on when it has answered ([`secret_read`]).
        if !quiet && self.hold_for_secrets(p) {
            return Ok(json!({"pending": "secrets"}));
        }
        // Never two jobs for one account at once: the calendar's job (a short one, but the
        // wide stretch every quarter of an hour is not) finishes first.
        let target = mailcraft_engine::p::u64(p, "account").or_else(|| self.server_accounts().first().copied());
        if target.is_some_and(|account| self.calendar_job_for(account)) {
            return Err(tl!("The calendar is being updated already.").to_string());
        }
        // A run starts, the owner's or one by itself: full messages paused by Stop go on.
        self.resume_fetch();
        // Send/Receive the owner asked for: the calendar and contacts follow the round.
        if !quiet {
            let accounts: Vec<Id> =
                target.into_iter().chain(p.get("account").is_none().then(|| self.server_accounts()).into_iter().flatten()).collect();
            for account in accounts {
                self.calendar_after_round(account);
            }
        }
        let account = match mailcraft_engine::p::u64(p, "account") {
            Some(account) => account,
            // Nobody in particular: every account with a server, one after the other.
            None => {
                let round = self.server_accounts();
                let none = || tl!("No account is connected to a mail server (File › Add Account)").to_string();
                if round.is_empty() {
                    return Err(none());
                }
                // One run of them all, in this order: the rest wait their turn.
                self.session.driver.round.begin_round(&round, quiet);
                self.session.sync_progress.begin(&round);
                // The Inbox of every account kept in step through Graph comes first (#276).
                self.queue_inbox_passes(&round, quiet);
                if let Some(started) = self.start_next_inbox_pass() {
                    return Ok(started);
                }
                self.session.driver.round.queue.pop_front().map(|(first, _)| first).ok_or_else(none)?
            }
        };
        // What the owner asks for goes at once; what starts by itself waits while the server turns the
        // sign-in away (#2804).
        let by = match self.session.quiet_run(account) {
            _ if !quiet => SignInFor::Owner,
            Some(by) => by,
            None => return Err(self.session.sign_in_trouble(account, false).map(|no| no.said.clone()).unwrap_or_default()),
        };
        // A message an earlier run handed to the server, whose answer never came back, may have
        // gone: it is held for the owner to look at, never sent again by itself (AU3-26).
        if let Some(first) = self.session.send_hold_unanswered(account) {
            self.status(first);
        }
        // An Exchange server account is kept in step through Exchange Web Services (#252).
        if self.session.mailbox.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Exchange) {
            return self.start_ews_mail(account, quiet, p);
        }
        // Nor has one kept in step over JMAP, where the host runs JMAP (M6).
        if self.services.jmap.is_some() && self.session.mailbox.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Jmap) {
            return self.start_jmap_mail(account, quiet, p);
        }
        if self.services.sync.is_none() {
            return Err(cant_connect());
        }
        // An account kept in step through Microsoft Graph has no IMAP leg at all (R3).
        if self.session.mailbox.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Microsoft) {
            let after_sign_in = p.get("afterSignIn").and_then(Value::as_bool).unwrap_or(false);
            let started = self.start_graph_mail(account, quiet);
            self.graph_after_sign_in = (after_sign_in && started.as_ref().is_ok_and(|v| v.get("started").is_some())).then_some(account);
            return started;
        }
        // What the owner typed is the account's from here on.
        if let Some(own) = self.session.mailbox.account(account).filter(|a| a.signs_in_with_password()).map(|a| a.outgoing_own_sign_in) {
            for (typed, outgoing) in [("password", false), ("smtpPassword", true)] {
                if let Some(pw) = p.get(typed).and_then(Value::as_str).filter(|_| own || !outgoing) {
                    self.type_password(account, outgoing, pw.into());
                }
            }
        }
        let mut request = self.session.run_request(account, by).map_err(|e| e.to_string())?;
        let mut outbox_left = false;
        // A run that only tells the server what changed here, when that is all it was started for.
        request.push_only = self.session.driver.round.push_only_next.remove(&account) && quiet && request.outbox.is_empty();
        let address = request.account.email.clone();
        if request.account.goa.is_some() {
            // The host resolves credentials from GOA on its worker; no local login or fallback.
        } else if let Some(oauth) = request.account.oauth.clone() {
            // Signed in on the provider's page: a token that is still good goes along; without
            // one the host renews it or the owner signs in, and this runs again after.
            let kept = self.tokens.get(&account).map(|t| t.refresh.clone()).filter(|r| !r.is_empty());
            let refresh = kept.or_else(|| self.remembered("refresh", account)).unwrap_or_default();
            // Good for the whole run: Microsoft ends an IMAP session the moment its token runs
            // out, folders still to go. ponytail: ten minutes covers a run; a longer first
            // download still meets the end, and the next run renews.
            // (A run that goes on after its Send/Receive already renewed once goes with the token
            // it has, refused or not: a second refusal waits for the next Send/Receive, #1844
            // review.)
            let retried = self.token_retried.contains(&account);
            match self
                .tokens
                .get(&account)
                .filter(|t| t.fresh_for(mailcraft_time::now(), 600) || (retried && !t.access.is_empty()))
                .map(|t| t.access.clone())
            {
                Some(access) => request.access_token = access,
                None => {
                    self.begin_sign_in(account, oauth, &address, refresh.to_string(), quiet, false)?;
                    return Ok(json!({"pending": "signIn", "account": account}));
                }
            }
            // Microsoft Graph first, for what it does better than the mail protocols: sending
            // (the answer says what it sent, and this runs again for the mail itself). The
            // calendar and contacts are not part of it: they come in a job of their own after
            // the round ([`calendar_sync`]), so that they never hold up the mail (#276).
            let after_graph = p.get("afterGraph").and_then(Value::as_bool).unwrap_or(false);
            // (Never a personal account's: Microsoft takes its mail through Graph and then bounces
            // it, #2603. Its SMTP leg sends it.)
            let microsoft = oauth.provider == mailcraft_model::OAuthProvider::Microsoft && !oauth.is_personal(&address);
            if !after_graph
                && microsoft
                && !refresh.is_empty()
                && !self.session.driver.calendar.consent_needed.contains(&account)
                && self.services.graph.is_some()
                && !request.outbox.is_empty()
            {
                let access = self.graph_access_for(account, false);
                let ask = GraphRequest {
                    account: request.account.clone(),
                    oauth: self.effective_oauth(oauth),
                    refresh: refresh.to_string(),
                    access,
                    outbox: request.outbox.clone(),
                    directory: false,
                    calendar: None,
                    changes: None,
                    asks: Vec::new(),
                    // (The calendar's own job asks for these: [`calendar_sync`].)
                    settings: false,
                    favorites: false,
                    favorites_scopes: false,
                    mail: None,
                    mail_pieces: None,
                    cancel: Default::default(),
                    // A renewed sign-in that isn't the account's own stops the run before the
                    // Outbox goes.
                    signer: Some(request.account.clone()),
                    contacts: None,
                };
                self.session.sync_status = tl!("Sending…").to_string();
                self.session.sync_progress.phase(account, SyncPhase::Sending);
                // What it sends is marked so, on disk, before it leaves (AU3-26).
                let opening = self.session.openings();
                let rx = self.hand_graph(account, ask)?;
                self.graph_rx = Some((account, quiet, false, opening, rx));
                self.graph_signer = self.signer(account);
                self.note_job_sign_in(crate::jobs::JobKind::Graph, account);
                return Ok(json!({"pending": "graph", "account": account}));
            }
            // What Graph sent, or couldn't say whether it sent, is not sent again by SMTP.
            let skip: Vec<Id> =
                p.get("skip").and_then(Value::as_array).map(|ids| ids.iter().filter_map(mailcraft_engine::p::whole).collect()).unwrap_or_default();
            request.outbox.retain(|m| !skip.contains(&m.id));
        } else {
            let Some(password) = self.mail_password(account, by) else {
                if quiet {
                    return Err(tl!("The account has to be signed in again.").to_string());
                }
                let dialog = dialogs::Dialog::open("password", self, &json!({"account": account}));
                return self.ask_in(dialog, "password");
            };
            self.passwords.insert(account, password.clone());
            request.password = password;
            // The outgoing server's own sign-in details, when the account has them (#1089).
            let own = self.session.mailbox.account(account).map(|a| (a.outgoing_own_sign_in, a.outgoing_login().to_string()));
            if let Some((true, login)) = own {
                request.smtp_username = Some(login);
                // A run with nothing to send never needs the outgoing server's password: asking
                // for it there would hold up receiving mail (#1089).
                if !request.outbox.is_empty() {
                    if !self.outgoing_passwords.contains_key(&account)
                        && let Some(pw) = self.remembered("smtp", account)
                    {
                        self.outgoing_passwords.insert(account, pw);
                    }
                    match self.outgoing_passwords.get(&account).cloned() {
                        Some(pw) => request.smtp_password = Some(pw),
                        // A run nobody asked for doesn't open a dialog: it brings the mail in, and
                        // what waits to go waits for the owner's Send/Receive.
                        None if quiet => {
                            request.outbox.clear();
                            outbox_left = true;
                        }
                        None => {
                            let dialog = dialogs::Dialog::open("password", self, &json!({"account": account, "outgoing": true}));
                            return self.ask_in(dialog, "outgoingPassword");
                        }
                    }
                }
            }
        }
        if self.services.sync.is_none() {
            return Err(tl!("This build can't connect to mail servers").to_string());
        }
        self.sync_run = Some((account, None, false, quiet));
        // The owner asked: a sign-in the server turned down for the downloads is tried again.
        if !quiet {
            self.jmap_refused.remove(&account);
        }
        self.sync_outbox_left = outbox_left;
        // (A refusal said by a run whose thread ended before its last piece is not this run's.)
        self.sync_refused = false;
        self.sync_signer = self.signer(account);
        // (Nor is a run that only sends word of the incoming server's password: nothing to keep.)
        (self.sync_password, self.sync_password_kept) = (Some(request.password.clone()), request.send_only);
        self.sync_outgoing_password = request
            .smtp_password
            .clone()
            .filter(|password| !password.is_empty())
            .and_then(|password| self.session.mailbox.account(account).map(|a| (Self::secret_key("smtp", a), password)));
        let opening = self.session.openings();
        // What it sends is marked so, on disk, before it leaves (AU3-26).
        let rx = match self.hand_imap(account, request) {
            Ok(rx) => rx,
            Err(why) => {
                self.sync_run = None;
                self.sync_outgoing_password = None;
                self.sync_sign_in_over();
                return Err(why);
            }
        };
        // A run that died without its last piece left its sums: this one starts from none (#2208).
        self.sync_totals = Default::default();
        self.sync_rx = Some(MailRun::Imap { account, opening, rx });
        self.session.sync_status = tl!("Sending and receiving…").to_string();
        Ok(json!({"started": true, "account": account}))
    }

    /// A Send/Receive of an account kept in step through Microsoft Graph (R3): one Graph job
    /// sends the Outbox, makes the folder changes made here, lists the folders and, when they are
    /// due, brings the calendar and the contacts; no IMAP, no SMTP. Its token is always renewed
    /// for the job, with `Mail.ReadWrite`.
    fn start_graph_mail(&mut self, account: Id, quiet: bool) -> Result<Value, String> {
        if self.offline() {
            return Err(crate::send_receive::said());
        }
        if self.services.graph.is_none() {
            return Err(tl!("This build can't connect to Microsoft").to_string());
        }
        // A shared mailbox is read with its owner's sign-in, at its own address (#70).
        if self.session.mailbox.account(account).is_some_and(|a| a.is_shared()) {
            return self.start_shared_mail(account, quiet);
        }
        use mailcraft_engine::sync_driver::{MailRefusal, MailStart, plan_graph_mail};
        let kept = self.tokens.get(&account).or(self.graph_tokens.get(&account)).map(|t| t.refresh.clone());
        let refresh = mailcraft_engine::sync_driver::refresh_token(kept.as_deref(), self.remembered("refresh", account).map(|r| r.to_string()));
        let plan = match plan_graph_mail(&mut self.session, account, quiet, refresh) {
            Ok(MailStart::Run(plan)) => *plan,
            // Nobody asked for this run: no page is put in front of the owner.
            Ok(MailStart::Quiet { address }) => return Err(i18n::fmt(tl!("Use Send/Receive to sign in to {address}"), &[("address", &address)])),
            Ok(MailStart::SignIn { oauth, address }) => {
                self.begin_sign_in(account, *oauth, &address, String::new(), false, true)?;
                return Ok(json!({"pending": "signIn", "account": account}));
            }
            Err(MailRefusal::AccountGone) => return Err(tl!("The account is gone").to_string()),
            Err(MailRefusal::NoSignIn) => return Err(tl!("This account has no sign-in with Microsoft").to_string()),
            Err(MailRefusal::NotGraph(why)) => return Err(why),
        };
        let (owner, oauth, refresh, mail) = (plan.owner, plan.oauth, plan.refresh, plan.mail);
        let signer = owner.clone();
        // The Outbox goes with the mail run itself (R3.4.2): sent as drafts or with `sendMail`,
        // and a message held there is not sent again by itself.
        let outbox: Vec<mailcraft_model::Message> = Vec::new();
        // The mail comes a piece at a time; a busy window holds the run back rather than letting
        // pieces pile up.
        let (pieces, taken) = std::sync::mpsc::sync_channel(8);
        let mut ask = GraphRequest {
            account: owner,
            oauth: self.effective_oauth(oauth),
            refresh,
            // (Renewed for the job: a token kept from another job may not cover the mail.)
            access: String::new(),
            outbox,
            // The calendar and the contacts are a job of their own after the round, so that they
            // never hold up the next mailbox's mail ([`calendar_sync`], #276).
            directory: false,
            calendar: None,
            changes: None,
            asks: Vec::new(),
            settings: false,
            // (The calendar's own job reads them, with a token that covers them.)
            favorites: false,
            favorites_scopes: false,
            mail: Some(mail),
            mail_pieces: Some(pieces),
            cancel: Default::default(),
            // A renewed sign-in that isn't the account's own stops the run before the Outbox or
            // anything of the mail goes.
            signer: Some(signer),
            contacts: None,
        };
        self.resume_fetch();
        ask.cancel = self.services.sync_cancel.begin();
        // What it sends is marked so, on disk, before it leaves (AU3-26).
        let opening = self.session.openings();
        let rx = self.hand_graph(account, ask)?;
        self.graph_pieces = Some(taken);
        self.graph_problems.clear();
        (self.graph_pieces_taken, self.graph_answered) = (0, false);
        self.sync_run = Some((account, None, false, quiet));
        self.graph_rx = Some((account, quiet, false, opening, rx));
        self.graph_signer = self.signer(account);
        self.note_job_sign_in(crate::jobs::JobKind::Graph, account);
        self.session.sync_status = tl!("Sending and receiving…").to_string();
        Ok(json!({"started": true, "account": account, "graph": true}))
    }

    /// Nobody has set this mailbox up: it holds only the placeholder account and no mail.
    pub fn needs_setup(&self) -> bool {
        let mb = &self.session.mailbox;
        mb.accounts.iter().all(|a| a.email.trim().is_empty()) && mb.messages.is_empty()
    }

    pub(crate) fn server_accounts(&self) -> Vec<Id> {
        // A JMAP account where the host runs JMAP (without, every run of it would end in a
        // refusal); the others where it opens mail connections, or, when it reaches no server
        // at all, to be told so.
        let runs = |a: &&mailcraft_model::Account| match a.kind {
            mailcraft_model::AccountKind::Jmap => self.services.jmap.is_some(),
            // (Where the host runs it, #252.)
            mailcraft_model::AccountKind::Exchange => self.services.ews.is_some(),
            kind => kind.has_server() && (self.services.sync.is_some() || self.services.jmap.is_none()),
        };
        self.session.mailbox.accounts.iter().filter(runs).map(|a| a.id).collect()
    }

    /// How much of `account` waits to go to its server: mail in the Outbox, and changes made here
    /// that the server hasn't been told.
    pub(crate) fn waiting_to_go(&self, account: Id) -> usize {
        mailcraft_engine::sync_driver::waiting_to_go(&self.session, account)
    }

    /// [`Self::waiting_to_go`] at `now`, for two counts that have to be at one time (#2950).
    pub(crate) fn waiting_to_go_at(&self, account: Id, now: i64) -> usize {
        mailcraft_engine::sync_driver::waiting_to_go_at(&self.session, account, now)
    }

    /// [`MailApp::waiting_to_go`] for the looks made every second and a half: no walk over every
    /// message while the mailbox is as it was at the last count
    /// ([`mailcraft_engine::sync_driver::waiting_to_go_looked`]).
    pub(crate) fn waiting_looked(&self, account: Id) -> usize {
        mailcraft_engine::sync_driver::waiting_to_go_looked(&self.session, account)
    }

    /// A run of `account` is over: what still waits to go to its server, and when that was seen.
    /// What a server refused, or what waits on the owner, then doesn't start a run every few
    /// seconds ([`MailApp::auto_sync`]), whichever way the account is kept in step. What was done
    /// here while the run was under way goes with one at the next look (#3543).
    pub(crate) fn note_pushed(&mut self, account: Id) {
        mailcraft_engine::sync_driver::run_ended(&mut self.session, account, now_ms());
    }

    /// What waits to go from `account` is not what its last run left undone: the next look
    /// ([`MailApp::auto_sync`]) starts a run for it without the wait a refusal is given.
    pub(crate) fn push_again_soon(&mut self, account: Id) {
        let waiting = self.waiting_to_go(account);
        self.session.driver.round.push_again_soon(account, waiting, now_ms());
    }

    /// The passwords and sign-ins in memory belong to the accounts of the mailbox they were given
    /// for: a mailbox that takes its place (File › Open, File › New, whatever the way) drops them
    /// all, since its accounts have ids of their own choosing and servers of their own naming.
    pub(crate) fn drop_secrets_if_replaced(&mut self) {
        let opening = self.session.openings();
        if opening != self.secrets_opening {
            self.secrets_opening = opening;
            // An agent's question about the mailbox that was open goes with it.
            agent_gate::forget(self);
            // The automatic replies' jobs and what waits to go up are the old mailbox's too.
            self.auto_replies_forget_if_replaced();
            self.forget_folder_look();
            // Work started for the old mailbox stays with it: every job is called off and its run
            // state forgotten, Send/Receive Progress included ([`jobs`]; what
            // still comes of one is let go of by its poll), the messages being fetched whole are
            // called off (`graph_fetch`), and a switch to Graph (its copy, its backup) is
            // forgotten.
            self.clear_jobs_on_replace();
            self.fetching.forget();
            self.session.driver.fetch.forget();
            self.forget_graph_switch();
            // And everything else the window holds of it: its windows, the dialog about it, what was typed for
            // its accounts, their sign-ins, and what goes by their ids ([`of_the_mailbox`]).
            windows::let_go_of_gone(self);
            self.close_dialog_of_the_mailbox();
            self.forget_kept_of_mailbox();
            // And a mailbox from a file is held back until its servers are confirmed.
            self.judge_mailbox();
            self.shared_address_judged = Some(opening);
        }
        // The one the window started with is never from a file, but two of its accounts may have
        // the same address all the same: then it is held back too, until the owner has seen where
        // each connects (AU3-03). Before anything is read from the credential store for it.
        if self.shared_address_judged != Some(opening) {
            self.shared_address_judged = Some(opening);
            if !self.unconfirmed && self.has_shared_address() {
                self.judge_mailbox();
            }
        }
    }

    /// Whether a Send/Receive for `account` can go ahead without asking anybody anything: its
    /// password or sign-in is at hand, in memory or with the operating system.
    fn can_sync_quietly(&self, account: Id) -> bool {
        // A shared mailbox the server wouldn't open waits for the owner to ask (#70); one that
        // can be read is read with its owner's sign-in.
        if self.shared_refused.contains_key(&account) {
            return false;
        }
        let account = self.session.mailbox.owner_of(account).map_or(account, |owner| owner.id);
        let Some(a) = self.session.mailbox.account(account) else { return false };
        if a.goa.is_some() {
            return self.services.gnome_discovery().is_some();
        }
        // (A JMAP account's secret is in memory only, never with the operating system; and one its
        // server turned down waits for the owner.)
        if a.kind == mailcraft_model::AccountKind::Jmap {
            return !self.jmap_refused.contains(&account) && self.jmap_secret(account).is_some();
        }
        // (An Exchange server account's password is in memory only, for now; and one its server turned
        // down waits for the owner.)
        if a.kind == mailcraft_model::AccountKind::Exchange {
            return !self.jmap_refused.contains(&account) && self.ews_secret(account).is_some();
        }
        if a.oauth.is_some() {
            let kept = self.tokens.get(&account).is_some_and(|t| t.fresh(mailcraft_time::now()) || !t.refresh.is_empty());
            self.services.sign_in.is_some() && (kept || self.remembered("refresh", account).is_some())
        } else {
            // (The outgoing server's own sign-in, #1089, is never needed: a quiet run without its
            // password brings the mail in and leaves the Outbox for the owner's Send/Receive.)
            self.session.quiet_run(account).is_some_and(|by| self.mail_password(account, by).is_some())
        }
    }

    /// Send/Receive without being asked: the next account of a round that is under way, or a new
    /// round when the app starts and every few minutes after (the owner's `syncMinutes`). A round
    /// that started by itself skips accounts it would have to ask about.
    fn auto_sync(&mut self) {
        // What its accounts' servers said before the last restart, once.
        if self.sign_in_troubles_said != Some(self.session.openings()) {
            self.sign_in_troubles_said = Some(self.session.openings());
            for account in self.server_accounts() {
                self.say_sign_in_troubles(account);
            }
        }
        // Something the owner did (a read mark, a move, a message to send) waits while a long run
        // is still bringing mail down: the run is called off, which loses nothing, and the next
        // one tells the server first.
        // (Whichever way the account is kept in step: a Graph run too, #274.)
        if self.session.driver.auto_sync()
            && self.syncing()
            && let Some((whose, Some(baseline), false, quiet)) = self.sync_run
            && self.session.driver.round.run_look_due(true, now_ms())
            && self.waiting_looked(whose) > baseline
            // (The folder on screen read by itself is called off quietly: no word in the status
            // line, and no run of the account started after it; the change goes up as any does,
            // and the folder is read after, #2367 review.)
            && !self.folder_look_gives_way_to_changes(whose)
        {
            self.services.sync_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            self.sync_run = Some((whose, Some(baseline), true, quiet));
            self.session.sync_status = tl!("Sending your changes…").to_string();
        }
        // What was done to another Exchange account goes up beside a long read, not after it.
        self.ews_extra_runs();
        let busy =
            self.sync_rx.is_some() || self.graph_rx.is_some() || self.signing_in.is_some() || self.approving() || self.graph_switch_copy.is_some();
        // (Working offline, nothing starts by itself either: mail waits in the Outbox.)
        if !self.services.can_sync() || busy || self.dialog.is_some() || self.offline() {
            return;
        }
        // The round's Inbox passes come before anything else of it (#276); neither starts while
        // the calendar's job is at work for the account: it is a short wait.
        if self.session.driver.round.inbox_front_blocked(|account| self.calendar_job_for(account)) || self.start_next_inbox_pass().is_some() {
            return;
        }
        use mailcraft_engine::sync_driver::{Next, Waiting};
        let next = {
            // (The line is the engine's; whether an account's calendar job is at work is the window's,
            // and so is whether what was done to it is going up beside the run: it waits for that.)
            // (It waits, too, while whole runs of other Exchange accounts are under way, as it waits for
            // the first run: start_sync turns a start down then, and the account would be left out.
            // And while a run waits for its marks to be written: that run holds the one send gate.)
            let front_busy = self.session.driver.round.queue.front().is_some_and(|(account, _)| {
                self.calendar_job_for(*account) || self.ews_extra_for(*account) || self.ews_extra_syncing() || self.send_gate.is_some()
            });
            self.session.driver.round.next(|_| front_busy)
        };
        match next {
            Next::Wait => return,
            Next::Start { account, quiet } => {
                // An account that would have to ask, or can't start, is left out of the run.
                let started = (!quiet || self.can_sync_quietly(account)) && self.start_sync(&json!({"account": account, "quiet": quiet})).is_ok();
                if !started {
                    self.session.sync_progress.leave_out(account);
                }
                return;
            }
            Next::Idle => {}
        }
        // The owner pressed Send in a JMAP account whose secret isn't at hand: asked for now (M6).
        if self.ask_for_jmap_send() {
            return;
        }
        // An Exchange server account turned down while another question was open: asked now (#971).
        if self.ask_ews_again() || self.ask_password_again() {
            return;
        }
        self.settle_progress();
        let minutes = f64::from(self.session.prefs.sync_minutes);
        let now = now_ms();
        // Something made here waits to go out (a message to send, a read mark, a move): it
        // doesn't wait for the next round. Looked at every few seconds; what didn't go through
        // last time is left for a few minutes unless there is more of it.
        if self.session.driver.round.push_look_due(self.session.driver.auto_sync(), now) {
            let waiting: Vec<Waiting> =
                self.server_accounts().into_iter().map(|account| Waiting { account, count: self.waiting_looked(account) }).collect();
            let due: Vec<Id> = self.session.driver.round.pushes_due(&waiting, now).into_iter().filter(|a| self.can_sync_quietly(*a)).collect();
            if let Some(round) = self.session.driver.round.queue_pushes(&due) {
                self.session.sync_progress.begin(&round);
                return;
            }
        }
        if !self.session.driver.round.round_due(self.session.driver.auto_sync(), minutes, now) {
            return;
        }
        // The first round comes with the window, while the background read of the credential store
        // is still out: starting it now would leave out every account whose password is only there
        // (#1468), and the next round is minutes away. It waits for the answer.
        if self.secret_read.is_some() {
            return;
        }
        let round = self.session.begin_auto_round(self.server_accounts(), now);
        if !round.is_empty() {
            self.session.sync_progress.begin(&round);
            self.queue_inbox_passes(&round, true);
        }
    }

    /// Nothing of a Send/Receive is under way or waiting to start, but Send/Receive Progress
    /// still has accounts running or waiting (a run that ended without its last piece, a sign-in
    /// or a password that came to nothing): the run is over, and what never started is left out.
    fn settle_progress(&mut self) {
        use mailcraft_engine::cmd::sync_progress::RunState;
        if !self.session.sync_progress.running() || !self.session.driver.round.queue.is_empty() || self.syncing() || self.graph_rx.is_some() {
            return;
        }
        let rows: Vec<(Id, RunState)> = self.session.sync_progress.accounts.iter().map(|r| (r.account, r.state)).collect();
        for (account, state) in rows {
            match state {
                RunState::Waiting => {
                    self.session.sync_progress.leave_out(account);
                }
                RunState::Running => {
                    let now = self.session.now();
                    self.session.sync_progress.count_full_if_due(&self.session.mailbox, account, now);
                    self.session.sync_progress.end(account, false);
                }
                RunState::Done | RunState::Stopped | RunState::Skipped => {}
            }
        }
    }

    /// Whether the owner still has to allow sending, calendar and contacts through Microsoft for
    /// `account` ("Connect calendar and contacts").
    pub fn graph_consent_needed(&self, account: Id) -> bool {
        self.session.driver.calendar.consent_needed.contains(&account)
    }

    /// Graph answered: keep its token, take in the calendar and contacts, file what it sent, and
    /// go on with the mail (for an account kept in step through Graph: take its folders in, and
    /// the run is over). Public for a host's tests, which have no window.
    pub fn poll_graph(&mut self) {
        let Some((account, quiet, directory, opening, _)) = &self.graph_rx else { return };
        let (account, quiet, directory, opening) = (*account, *quiet, *directory, *opening);
        // Another mailbox took the place of the one the job was for: its accounts are other
        // accounts, whatever their ids and addresses, and what the job brings is nobody's
        // (AU3-09, AU3-10). The run is called off; what it sent is found held at its file's next
        // run.
        if opening != self.session.openings() {
            log::info!("graph: the answer is for a mailbox that is no longer open; let go of");
            self.forget_mail_runs();
            return;
        }
        // The mail's pieces first, each taken in as it comes; the job's answer is looked at once
        // the last of them is in.
        if let Some(pieces) = &self.graph_pieces {
            let mut taken = Vec::new();
            let mut over = false;
            // A few a frame: each one redraws the lists, and the window should stay quick.
            for _ in 0..4 {
                match pieces.try_recv() {
                    Ok(piece) => taken.push(piece),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        over = true;
                        break;
                    }
                }
            }
            for piece in taken {
                self.graph_pieces_taken = self.graph_pieces_taken.saturating_add(1);
                self.graph_answered |= piece.answered();
                // New mail may be waiting to be fetched whole: the background looks again.
                if !piece.pages.is_empty() {
                    self.session.driver.fetch.wake();
                }
                // A shared mailbox the server won't open for the owner (#70).
                if let Some(why) = piece.refused {
                    self.shared_refused.insert(account, why);
                }
                // The Inbox checked by itself leaves Send/Receive Progress and the status as
                // they were: it is quiet (#276).
                let kept = self.inbox_check.under_way().then(|| (self.session.sync_progress.clone(), self.session.sync_status.clone()));
                match mailcraft_engine::cmd::graph_mail::apply_graph_mail(&mut self.session, piece) {
                    Ok(said) => {
                        crate::alerts::downloaded(self, &said);
                        let errors =
                            said["errors"].as_array().map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>());
                        self.graph_problems.extend(errors.unwrap_or_default());
                    }
                    Err(e) => {
                        self.graph_problems.push(e.to_string());
                        self.session.driver.sending.doubted();
                    }
                }
                if let Some((progress, status)) = kept {
                    (self.session.sync_progress, self.session.sync_status) = (progress, status);
                }
            }
            // Its first piece made the changes made here and sent the Outbox; what waits beyond
            // what waits now was done here since, and calls the run off ([`MailApp::auto_sync`]).
            if self.graph_pieces_taken > 0
                && let Some((whose, None, false, q)) = self.sync_run
                && whose == account
            {
                self.sync_run = Some((whose, Some(self.waiting_to_go(whose)), false, q));
            }
            // A shared mailbox being added is kept once its Inbox is read, not after all its mail.
            if self.inbox_run.is_none() {
                self.shared_check_piece(account, over);
            }
            if !over {
                return;
            }
            self.graph_pieces = None;
            // The mail is in; the calendar and contacts come next (not after the Inbox pass).
            if self.inbox_run.is_none() && self.session.sync_progress.holding(account) {
                self.session.sync_progress.phase(account, SyncPhase::CalendarAndContacts);
            }
        }
        let Some((_, _, _, _, rx)) = &self.graph_rx else { return };
        let (mut result, answered) = match rx.try_recv() {
            Ok(r) => (r, true),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                log::warn!("graph, account {account}: the job ended without an answer (its thread ended early)");
                self.session.end_run_unfinished(account);
                (GraphResult { account, ..Default::default() }, false)
            }
        };
        self.graph_rx = None;
        let signer = self.graph_signer.take();
        // The owner changed how the account signs in while the job ran (another identity
        // provider, say): what it renewed is the old sign-in's, never kept under the new one,
        // whose provider it would be handed to (GHSA-m8gv-9w82-whgj). (Before the Inbox pass and
        // the shared mailbox take theirs.) A token refused was the old sign-in's too. The rest of
        // the answer is taken in: it says what was sent, which can't be let go of.
        if !self.job_sign_in_held(crate::jobs::JobKind::Graph, account) {
            result.tokens = None;
            result.token_refused = false;
        }
        // Whether Graph answered with anything of the mail, in a piece or in the job's answer.
        let graph_answered =
            std::mem::take(&mut self.graph_answered) || result.mail.as_ref().is_some_and(mailcraft_model::sync::GraphMailResult::answered);
        // The Inbox pass is over: the round goes on (#276).
        if self.inbox_run.take() == Some(account) {
            self.graph_pieces_taken = 0;
            return self.finish_inbox_pass(account, result, graph_answered, signer.as_deref());
        }
        // What was handed to Microsoft and whose answer was lost may have gone: held for the
        // owner, never sent again by itself (AU3-26).
        let (mut said, mut unsigned) = (Vec::new(), Vec::new());
        let now = self.session.now();
        if mailcraft_engine::cmd::graph_send::hold_lost(
            &mut self.session.mailbox,
            account,
            &result.unsure,
            "Microsoft",
            self.session.interface_language,
            &mut said,
        ) | mailcraft_engine::cmd::signing::hold_unsigned(
            &mut self.session.mailbox,
            account,
            &result.unsigned,
            now,
            self.session.interface_language,
            &mut unsigned,
        ) {
            self.session.mailbox_changed();
            if let Some(first) = said.first().or(unsigned.first()) {
                self.status(first.clone());
            }
        }
        let mut noted = false;
        for (id, addresses) in &result.blind_sent {
            noted |= mailcraft_engine::cmd::graph_send::note_blind_sent(&mut self.session.mailbox, account, *id, addresses);
        }
        if noted {
            self.session.mailbox_changed();
        }
        // Not Digitally signed as it was to be (#30): kept among the run's problems, so that the
        // account says it until the owner has seen it, not only in passing; an IMAP leg of the
        // same run that goes through cleanly doesn't clear it ([`MailApp::poll_sync`]).
        result.errors.extend(unsigned.iter().cloned());
        // What the run sent is filed by now, what it held for a lost answer is held, and the rest
        // (not tried, or Microsoft said later) didn't go: no message of the account is marked as
        // being sent any more. (A job that ended without an answer, or with a piece refused,
        // leaves them marked: they may have gone.)
        // ponytail: a host that doesn't stream (`result.mail`) has its sends cleared one by one
        // as they are taken in; one it didn't try is held at the next run.
        if answered && result.mail.is_none() {
            self.session.send_run_answered(account);
        }
        // Called off so that what the owner did could go out: it goes on at once, as it was.
        if self.sync_run.is_some_and(|(whose, ..)| whose == account)
            && let Some((whose, _, true, quiet)) = self.sync_run.take()
            && !self.session.driver.round.queue.iter().any(|(a, _)| *a == whose)
        {
            self.session.driver.round.queue.push_front((whose, quiet));
        }
        let streamed = std::mem::take(&mut self.graph_pieces_taken) > 0;
        let after_sign_in = self.graph_after_sign_in.take() == Some(account);
        // A shared mailbox's run is its mail alone (#70).
        if self.session.mailbox.account(account).is_some_and(|a| a.is_shared()) {
            return self.finish_shared_mail(account, quiet, result, graph_answered, signer.as_deref());
        }
        // The Favorites as Outlook has them, when they came along ([`favorites_sync`]).
        self.take_in_favorites(account, &mut result);
        let mut errors = result.errors;
        if result.token_refused {
            self.graph_tokens.remove(&account);
        }
        if let Some(tokens) = result.tokens
            && !self.signed_in_as_other(account, &tokens)
        {
            self.note_directory(account, &tokens.tenant);
            // The newest refresh token is the account's, for mail and Graph alike.
            if !tokens.refresh.is_empty() {
                self.remember("refresh", account, &tokens.refresh);
                if let Some(mail) = self.tokens.get_mut(&account) {
                    mail.refresh = tokens.refresh.clone();
                }
            }
            self.graph_tokens.insert(account, mailcraft_engine::sync_driver::kept_for_session(tokens, mailcraft_time::now()));
        }
        let kept_in_step = self.session.mailbox.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Microsoft);
        if result.consent_needed {
            // (An account kept in step through Graph is asked below, for its mail.)
            if self.session.driver.calendar.consent_needed.insert(account) && !quiet && !kept_in_step {
                self.status(tl!("Calendar and contacts need your permission: File › Info › Connect calendar and contacts"));
            }
        } else {
            self.session.driver.calendar.consent_needed.remove(&account);
        }
        // What the server said to the calendar changes it was told, then what it has now.
        let came = mailcraft_engine::sync_driver::CalendarCame {
            uploaded: result.uploaded.as_ref(),
            events: result.events.as_ref(),
            more_events: &result.more_events,
            calendars: result.calendars.as_ref(),
            categories: result.categories.as_ref(),
            extras_missing: result.extras_missing,
            ..Default::default()
        };
        let calendar_ok = self.take_in_calendar_of_sync(account, &came, &mut errors);
        let mut contacts_ok = false;
        if let Some(contacts) = &result.contacts {
            match mailcraft_engine::cmd::remote::apply_contacts(&mut self.session, contacts) {
                Ok(_) => contacts_ok = true,
                Err(e) => errors.push(i18n::fmt(tl!("The contacts couldn't be taken in: {error}"), &[("error", &e.to_string())])),
            }
        }
        if directory && calendar_ok && contacts_ok {
            self.session.driver.calendar.checked.insert(account, now_ms());
        }
        if !result.sent.is_empty() {
            // (A piece of the run, not the end of it: the mail server's leg comes next, and
            // Send/Receive Progress counts what was sent with what that brings.)
            let sent = mailcraft_model::sync::SyncResult {
                account,
                sent: result.sent.clone(),
                filed: result.sent.clone(),
                partial: !kept_in_step,
                ..Default::default()
            };
            if let Err(e) = mailcraft_engine::cmd::account::apply_sync(&mut self.session, sent) {
                errors.push(e.to_string());
            }
        }
        // An account kept in step through Graph: its folders, and the run is over (no IMAP leg).
        if kept_in_step {
            self.session.sync_progress.end(account, false);
            errors.append(&mut self.graph_problems);
            // What still waits after this run doesn't start another every few seconds.
            self.note_pushed(account);
            // A personal account's mail waits to go over SMTP for the owner's permission (#2603):
            // asked once; otherwise said.
            if result.smtp_consent_needed {
                if let Some(said) = self.smtp_send_needs_permission(account) {
                    errors.push(said);
                }
            } else if result.smtp_allowed {
                // (Only once a token for it was had: a run that couldn't ask, Microsoft busy, says
                // nothing of the permission, and the wait stays with its Ask again.)
                self.smtp_send_waits.remove(&account);
            }
            // No token for the mail: Microsoft wants the owner's say-so for it, or the sign-in has
            // run out. There is no IMAP leg to ask instead, so the owner is asked here (#124).
            if result.mail.is_none() && (result.consent_needed || result.sign_in_refused) {
                // (A permission still to be given is no sign-in that ran out.)
                if !result.consent_needed {
                    self.note_sign_in_needed_as(account, signer.as_deref(), true);
                }
                // What the run met before it was turned down (a renewal part-way through mail that
                // came a piece at a time) is its problems now, not the last run's (#1556 review).
                errors.dedup();
                self.note_sync_problems(account, &errors, true);
                self.graph_mail_needs_sign_in(account, quiet, after_sign_in, result.consent_needed);
                return;
            }
            // Graph answered, and no sign-in was refused on its way (a renewal part-way, #306): the
            // sign-in went through (#1556). Mail that came before a refusal is no proof of it, and
            // a run that brought only what went wrong is none either.
            if result.sign_in_refused {
                self.note_sign_in_needed_as(account, signer.as_deref(), true);
            } else if graph_answered {
                self.note_sign_in_needed_as(account, signer.as_deref(), false);
            }
            let status = self.session.sync_status.clone();
            match result.mail.take() {
                Some(mail) => match mailcraft_engine::cmd::graph_mail::apply_graph_mail(&mut self.session, mail) {
                    Ok(taken) => {
                        crate::alerts::downloaded(self, &taken);
                        let said = taken["errors"].as_array().map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>());
                        errors.extend(said.unwrap_or_default());
                    }
                    Err(e) => errors.push(e.to_string()),
                },
                // The mail came a piece at a time, each taken in as it came: the job's own answer
                // has none of it, and the run is over.
                None if streamed => {
                    if status == tl!("Sending and receiving…") {
                        self.session.sync_status.clear();
                    }
                }
                // No answer for the folders (Graph wasn't reached, or the job ended early): what
                // the job said is why, and it is logged with the rest of the problems below.
                None => {
                    if errors.is_empty() {
                        log::warn!("graph mail, account {account}: the run ended without the mail, and nothing said why");
                    } else {
                        log::warn!("graph mail, account {account}: the run ended without the mail");
                    }
                    if status == tl!("Sending and receiving…") {
                        self.session.sync_status.clear();
                    }
                }
            }
            errors.dedup();
            if !errors.is_empty() {
                self.session.sync_status = errors.first().cloned().unwrap_or_default();
            } else if self.session.sync_status == tl!("Sending and receiving…") {
                // The run is over: it never says it is still going.
                self.session.sync_status.clear();
            }
            self.note_sync_problems(account, &errors, true);
            return;
        }
        self.note_sync_problems(account, &errors, false);
        let skip: Vec<Id> = result.sent.iter().chain(&result.held).copied().chain(result.unsigned.iter().map(|u| u.message)).collect();
        match self.start_sync(&json!({"account": account, "quiet": quiet, "afterGraph": true, "skip": skip})) {
            Err(e) => {
                self.session.sync_progress.end(account, false);
                self.session.sync_status.clear();
                self.status(e);
            }
            // The IMAP leg's run counts them among its own problems.
            Ok(_) => self.sync_totals.errors.extend(unsigned),
        }
    }

    /// A Graph run of an account kept in step through Graph got no token for the mail: the owner
    /// signs in with Microsoft for it when they asked for the run (the run goes on once they
    /// have), and is told how when they didn't.
    fn graph_mail_needs_sign_in(&mut self, account: Id, quiet: bool, after_sign_in: bool, consent: bool) {
        self.session.sync_status.clear();
        let Some(owner) = self.session.mailbox.account(account).cloned() else { return };
        let why = if consent { "the sign-in needs permission for the mail" } else { "the sign-in was refused" };
        // Just signed in, and still refused: another trip to Microsoft's page wouldn't change it.
        if after_sign_in {
            log::warn!("graph mail, account {account}: {why} straight after signing in; not asking again");
            self.status(i18n::fmt(
                tl!("Signed in, but Microsoft still won't let MailCraft read the mail of {account}. Try Send/Receive again later."),
                &[("account", &owner.email)],
            ));
            return;
        }
        let Some(oauth) = owner.oauth.clone() else {
            log::warn!("graph mail, account {account}: {why}, and the account has no sign-in with Microsoft");
            self.status(tl!("This account has no sign-in with Microsoft"));
            return;
        };
        if quiet {
            log::warn!("graph mail, account {account}: {why}; waiting for the owner to press Send/Receive");
            self.status(i18n::fmt(tl!("Sign in to Microsoft again to get the mail of {account}: press Send/Receive"), &[("account", &owner.email)]));
            return;
        }
        log::warn!("graph mail, account {account}: {why}; asking the owner to sign in");
        // What an earlier run said is over: the sign-in's own words take its place.
        self.status_msg = None;
        // A refused sign-in's refresh token is no good to anybody: a fresh sign-in replaces it.
        if !consent {
            self.graph_tokens.remove(&account);
            self.tokens.remove(&account);
        }
        if let Err(e) = self.begin_sign_in(account, oauth, &owner.email, String::new(), false, true) {
            self.status(e);
        }
    }

    /// Whether the owner is being signed in on a provider's page.
    pub fn signing_in(&self) -> bool {
        self.signing_in.is_some()
    }

    /// The sign-in came back: keep the tokens for the session and carry on with the Send/Receive
    /// that asked for them; or say why not. (Public for a host's tests, which have no window.)
    pub fn poll_sign_in(&mut self) {
        let Some(waiting) = &self.signing_in else { return };
        let answer = match waiting.rx.try_recv() {
            Ok(answer) => answer,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(tl!("Signing in stopped unexpectedly").to_string()),
        };
        let (account, for_graph, for_favorites) = (waiting.account, waiting.graph, waiting.favorites);
        let snapshot = waiting.snapshot.clone();
        let asked_for = !waiting.quiet;
<<<<<<< HEAD
        let (for_shared, for_shared_send, for_shared_calendars) = (waiting.shared, waiting.shared_send, waiting.shared_calendars);
        let for_tasks = waiting.tasks;
        let for_rules = waiting.rules;
        let for_replies = waiting.replies;
        let for_google_tasks = waiting.google_tasks;
=======
        let (for_shared, for_sync) = (waiting.shared, waiting.sync);
>>>>>>> upstream/main
        let started_under = waiting.opening;
        let on_the_page = waiting.browser;
        let refresh_refused = waiting.refresh_refused.load(std::sync::atomic::Ordering::Relaxed);
        let client = waiting.client.clone();
        self.signing_in = None;
        // Another mailbox took the place of the one it was for: its accounts are other accounts,
        // whatever their ids, and this answer is nobody's.
        if started_under != self.session.openings() {
            self.session.sync_status.clear();
            return;
        }
        // A day at most, whatever the provider said; a sign-in is asked for again after.
        let now = mailcraft_time::now();
        let answer = answer.and_then(|tokens| {
            if tokens.access.is_empty() {
                Err(tl!("Signing in brought nothing back").to_string())
            } else {
                Ok(Tokens { expires_at: tokens.expires_at.clamp(now, now.saturating_add(86_400)), ..tokens })
            }
        });
        if account == 0 {
            // For an account that is being set up: its dialog takes it from here.
            self.session.sync_status.clear();
            self.setup_sign_in = Some(answer);
            self.setup_client = Some(client);
            return;
        }
        // A removed or changed credential identity cannot take a late response, even if an ID
        // was reused or the host ignored cancellation. Ordinary account preferences can change.
        let same_identity =
            snapshot.as_ref().zip(self.session.mailbox.account(account)).is_some_and(|(before, after)| Self::same_sign_in_identity(before, after));
        if !same_identity {
            self.session.sync_status.clear();
            return;
        }
        // Nor is an answer the account's when any other setting that decides a sign-in changed, the
        // application in File › Options among them (#1556): whether the owner signed in or not, it
        // says nothing of the sign-in the account has now. It ends as one that was called off.
        let same_settings = snapshot.as_ref().zip(self.session.mailbox.account(account)).is_some_and(|(before, after)| {
            use mailcraft_engine::cmd::account::sign_in_identity;
            sign_in_identity(before) == sign_in_identity(after) && after.oauth.clone().is_none_or(|o| self.effective_oauth(o).client_id == client)
        });
        if !same_settings {
            log::info!("sign-in: the account's settings changed meanwhile; the answer is let go of");
            let said = tl!("Sign-in cancelled").to_string();
            self.token_retried.remove(&account);
            if for_sync {
                self.sync_page_for_nobody(account, said.clone(), for_shared);
            }
            self.session.sync_status = if asked_for { said } else { String::new() };
            return;
        }
        // Signed in on the page: what it now covers may let the automatic replies be read.
        if on_the_page && answer.is_ok() {
            self.auto_replies_signed_in_on_page(account);
        }
        // A sign-in that came back for this account, through `client`: whose grant it holds now
        // (#2633). (Every answer that is the account's own is taken in below, whichever kind.)
        if let Ok(tokens) = &answer
            && !self.signed_in_as_other(account, tokens)
        {
            self.microsoft_signed_in_with(account, client, &tokens.tenant);
            // Signed in on the page, as themselves: the account is (#1556), whichever page it was
            // and whatever it then allows. A token renewed by itself is no proof the mail server
            // takes it: the run that goes with it says so, and the mark of an account whose server
            // turns every new token down doesn't come and go.
            if on_the_page {
                self.note_sign_in_needed(account, false);
            }
        }
<<<<<<< HEAD
        // Proddyt Labs fork: for keeping the tasks in step with Google Tasks: they are, now, or why
        // not is said.
        if for_google_tasks {
            return self.google_tasks_signed_in(account, answer);
        }
        // For keeping the tasks in step with Microsoft To Do (#248): they are, now, or why not is said.
        if for_tasks {
            return self.tasks_signed_in(account, answer);
        }
        // For keeping rules on the server (#566): those waiting go now, or why not is said.
        if for_rules {
            return self.rules_signed_in(account, answer);
        }
        // For changing the automatic replies: the change that waited goes now, or why not is said.
        if for_replies {
            return self.replies_signed_in(account, answer);
        }
        // For reading the calendars opened by address (#70): they are read now, or why not is said.
        if for_shared_calendars {
            return self.opened_calendars_signed_in(account, answer);
=======
        // The one page for an older sign-in: everything that waited for it goes on now (a shared
        // mailbox that was to be read is read), or why not is said.
        if for_sync {
            return self.sync_signed_in(account, answer, for_shared);
>>>>>>> upstream/main
        }
        // The owner picks who signs in on the page: it has to be this account. Somebody else's
        // tokens are neither used nor remembered, mail's or Graph's (#103).
        if let Ok(tokens) = &answer {
            if self.signed_in_as_other(account, tokens) {
                return;
            }
            // Which kind of Microsoft account it is, as the sign-in says ([`favorites_sync`]).
            self.note_directory(account, &tokens.tenant);
        }
        if for_graph {
            // "Connect calendar and contacts": the token is Graph's; the next run uses it.
            match answer {
                Ok(tokens) => {
                    if !tokens.refresh.is_empty() {
                        self.remember("refresh", account, &tokens.refresh);
                        if let Some(mail) = self.tokens.get_mut(&account) {
                            mail.refresh = tokens.refresh.clone();
                        }
                    }
                    self.graph_tokens.insert(account, tokens);
                    self.session.driver.calendar.consent_needed.remove(&account);
                    self.session.driver.calendar.checked.remove(&account);
                    // Calendar changes that waited for this permission go now.
                    self.calendar_connected(account);
                    // Asked for with the Favorites' permissions, the token is good for them, and
                    // they are read at once. Asked for without, it may not be: an account that
                    // has Outlook's list is not to lose it to a token that can't read it.
                    if for_favorites {
                        self.favorites_connected(account);
                    } else if self.session.mailbox.favorites_from_server.iter().any(|list| list.account == account) {
                        self.favorites_token_is_plain(account);
                    }
                    // (A Send/Receive that is under way already, as the first one of an account
                    // that was just added is, brings what this one would: the Favorites are
                    // read by the calendar's own job either way.)
                    let busy = for_favorites && (self.sync_rx.is_some() || self.graph_rx.is_some());
                    if busy {
                        self.session.sync_status.clear();
                    } else if let Err(e) = self.start_sync(&json!({"account": account, "afterSignIn": true})) {
                        self.session.sync_status.clear();
                        self.status(e);
                    }
                }
                // The Favorites were not to be had: said under their heading, or in the status
                // bar; nothing else is any different for it.
                Err(e) if for_favorites => {
                    self.session.sync_status.clear();
                    self.favorites_refused(account, &e);
                }
                Err(e) => {
                    self.session.sync_status.clear();
                    self.sign_in_came_to_nothing(account, &e, asked_for);
                }
            }
            return;
        }
        match answer {
            Ok(tokens) => {
                self.remember("refresh", account, &tokens.refresh);
                self.tokens.insert(account, tokens);
                // (A renewal nobody asked for goes on as quietly as it began: no page opens for
                // the run after it, #1844 review.)
                if let Err(e) = self.start_sync(&json!({"account": account, "quiet": !asked_for})) {
                    self.token_retried.remove(&account);
                    self.session.sync_status.clear();
                    self.status(e);
                }
            }
            Err(e) => {
                // A confirmed revoked Google refresh grant is different from a closed browser,
                // denied consent or transient network failure. Delete only this account's
                // old key and in-memory tokens; a later owner-initiated sync opens the browser.
                if e == approval::GOOGLE_REAUTH_REQUIRED
                    && let Some(saved) = self.session.mailbox.account(account).cloned()
                    && saved.oauth.as_ref().is_some_and(|oauth| oauth.provider == mailcraft_model::OAuthProvider::Google)
                {
                    self.forget_secrets(&saved, &["refresh"], false);
                    self.tokens.remove(&account);
                } else if let Some(tokens) = self.tokens.get_mut(&account) {
                    // A retry may renew the otherwise usable refresh grant. Never erase it
                    // merely because the sign-in window was closed or the network failed.
                    tokens.access.clear();
                }
                // A renewal after a refused token that came to nothing: the next run may try again.
                self.token_retried.remove(&account);
                // The provider no longer takes the account's sign-in: said until one goes
                // through (#1556), however the page after that ended. (Not a page closed by
                // itself, nor the provider out of reach.)
                let email = self.session.mailbox.account(account).map(|a| a.email.clone()).unwrap_or_default();
                if refresh_refused || approval::needs_sign_in(&e, &email, !asked_for, !on_the_page) {
                    self.note_sign_in_needed(account, true);
                }
                self.session.sync_status.clear();
                self.note_sync_problems(account, std::slice::from_ref(&e), false);
                self.sign_in_came_to_nothing(account, &e, asked_for);
                // (What waited for the run that was to follow doesn't ask the provider again at
                // every look, as after a run that failed: all of it, whatever a run that never
                // went had noted.)
                self.session.driver.round.run_had.remove(&account);
                self.note_pushed(account);
            }
        }
    }

    /// A server refused an account's access token during a run (it ran out early, or the provider
    /// revoked it): the token is renewed with the refresh token at once and the run goes again,
    /// once, rather than leaving the mail for the next Send/Receive. Only for an account that
    /// signs in on a provider's page and has a refresh token to renew with; a run nobody asked
    /// for never opens the browser for it (a renewal refused then waits for the owner).
    fn retry_refused_token(&mut self, account: Id, quiet: bool) {
        let Some(a) = self.session.mailbox.account(account) else { return };
        let Some(oauth) = a.oauth.clone() else { return };
        let address = a.email.clone();
        let kept = self.tokens.get(&account).map(|t| t.refresh.clone()).filter(|r| !r.is_empty());
        let Some(refresh) = kept.or_else(|| self.remembered("refresh", account)) else { return };
        if self.sync_rx.is_some() || self.graph_rx.is_some() || self.offline() {
            return;
        }
        log::info!("send/receive: the server refused the access token; renewing it and trying once more");
        // (Marked only once the renewal is on its way, and only for this account: one that
        // can't start, another account's sign-in waiting, say, leaves every other account's mark
        // as it was. Its words are not logged: they may name the address, #1844 review.)
        match self.begin_sign_in(account, oauth, &address, refresh.to_string(), quiet, false) {
            Ok(()) => {
                self.token_retried.insert(account);
            }
            Err(_) => log::warn!("send/receive: the renewal after a refused token didn't start"),
        }
    }

    /// A sign-in of an account that exists (to its mail, or for its calendar and contacts)
    /// brought no tokens: `error` says why, in the status bar. When it is that an administrator
    /// of the organisation has to approve MailCraft first, and the owner had asked for the
    /// sign-in, the page that says what to do next comes up as well ([`approval`]): the owner
    /// has just come back from a page of Microsoft's that said no, and is not left with a line
    /// at the foot of the window. Never for a sign-in nobody asked for, and never over another
    /// dialog.
    fn sign_in_came_to_nothing(&mut self, account: Id, error: &str, asked_for: bool) {
        log::warn!("sign-in, account {account}: ended without signing in ({:?})", approval::SignInEnd::of(error));
        if approval::SignInEnd::of(error) == approval::SignInEnd::Approval && asked_for && self.dialog.is_none() {
            let dialog = dialogs::Dialog::open("account", self, &json!({"id": account, "page": "approval"}));
            self.set_dialog(dialog);
        }
        let email = self.session.mailbox.account(account).map(|a| a.email.clone()).unwrap_or_default();
        self.status(approval::said_in_language(error, &email));
    }

    /// Whether the last Send/Receive of any account had problems.
    pub fn has_sync_problems(&self) -> bool {
        !self.sync_problems.is_empty()
    }

    /// What the status bar says now and what the last Send/Receive found wrong, as one text, for a
    /// host's tests (which have no window to look at).
    #[doc(hidden)]
    pub fn said_text(&self) -> String {
        let status = self.status_msg.as_ref().map(|(said, _)| said.as_str()).unwrap_or_default();
        format!("{status}\n{}", self.sync_problem_lines().join("\n"))
    }

    /// What went wrong in the last Send/Receive, account by account, as lines to show and copy.
    pub(crate) fn sync_problem_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (_, name, at, lines) in &self.sync_problems {
            out.push(format!("{name} — {at}"));
            out.extend(lines.iter().map(|l| format!("  {}", problem_line(l))));
        }
        out
    }

    /// The problems kept for `account`, as lines to show.
    pub(crate) fn account_problem_lines(&self, account: Id) -> Vec<String> {
        self.sync_problems.iter().find(|(a, ..)| *a == account).map(|(.., lines)| lines.iter().map(problem_line).collect()).unwrap_or_default()
    }

    /// Keep what a Send/Receive said went wrong (the log gets how many and each new text, cut short); a run without
    /// problems clears what was kept for its account.
    fn note_sync_problems(&mut self, account: Id, errors: &[String], finished: bool) {
        self.note_problems_from("mail", account, errors, None, finished);
    }

    /// [`MailApp::note_sync_problems`] for a job of its own (`source`: calendar, tasks, rules, categories, shared
    /// mailboxes): each keeps its own memory of what the log has said. `logged` is what goes in the
    /// log for `errors`, line for line: only texts told as [`mailcraft_i18n::Text`] have any (with
    /// their values put aside); a free text names subjects and folders in quotes that nothing
    /// here can be sure of, so of those the log has the count alone.
    fn note_problems_from(&mut self, source: &'static str, account: Id, errors: &[String], logged: Option<&[String]>, finished: bool) {
        // Mail's answers come piece by piece and its run ends with `finished`; another job's
        // answer is its whole run.
        let ends = finished || source != "mail";
        if errors.is_empty() {
            if finished {
                self.sync_problems.retain(|(a, ..)| *a != account);
            }
            if ends {
                self.logged_problems.forget(account, source);
                self.logged_problems.end_run(account, source);
            }
            return;
        }
        // The lines name subjects, addresses and folders: the log gets how many there were and,
        // for a text told with its values apart, each new text cut short (see `problem_log`).
        log::warn!("send/receive, account {account} ({source}): {} problem(s) reported", errors.len());
        if let Some(logged) = logged {
            self.logged_problems.log_new(account, source, logged);
        }
        if ends {
            self.logged_problems.end_run(account, source);
        }
        self.keep_sync_problems(account, errors);
    }

    /// [`MailApp::note_sync_problems`] for problems a host told as texts, to be said in the
    /// interface's language (#872). It goes through that, which logs and keeps them in English,
    /// and then puts the texts in place of the lines it kept. What is logged has every value of
    /// the texts put aside.
    fn note_said_problems(&mut self, account: Id, errors: Vec<mailcraft_i18n::Text>, finished: bool) {
        let english: Vec<String> = errors.iter().map(ToString::to_string).collect();
        let logged: Vec<String> = errors.iter().map(problem_log::masked).collect();
        self.note_problems_from("mail", account, &english, Some(&logged), finished);
        let Some((.., lines)) = self.sync_problems.iter_mut().find(|(a, ..)| *a == account) else { return };
        // (The newest lines are the last; of a very long run only the last ones were kept.)
        let kept = errors.len().min(lines.len());
        let from = lines.len() - kept;
        for (slot, said) in lines[from..].iter_mut().zip(errors.into_iter().skip(english.len() - kept)) {
            *slot = bounded_problem(said);
        }
    }

    /// Keep lines for the Send/Receive problems report without putting them in the log: what
    /// names an item (a line about an appointment, with its title) is for the owner to read,
    /// and whoever wrote it has logged what kind of thing happened.
    pub(crate) fn keep_sync_problems(&mut self, account: Id, errors: &[String]) {
        self.keep_said_problems(account, errors.iter().map(|e| mailcraft_i18n::Text::verbatim(e.clone())).collect());
    }

    /// [`MailApp::keep_sync_problems`] for problems a host told as texts.
    fn keep_said_problems(&mut self, account: Id, problems: Vec<mailcraft_i18n::Text>) {
        if problems.is_empty() {
            return;
        }
        let name = self.session.mailbox.account(account).map(crate::nav::account_title).unwrap_or_default();
        let at = crate::dates::clock(self.session.local_now(), self.session.prefs.twelve_hour);
        let problems: Vec<mailcraft_i18n::Text> = problems.into_iter().map(bounded_problem).collect();
        match self.sync_problems.iter_mut().find(|(a, ..)| *a == account) {
            Some((_, _, when, lines)) => {
                *when = at;
                lines.extend(problems);
                let extra = lines.len().saturating_sub(60);
                lines.drain(..extra);
            }
            None => self.sync_problems.push((account, name, at, problems.into_iter().take(60).collect())),
        }
    }

    /// What the status bar says when a Send/Receive of `account` is over: `summary`, or, when
    /// that is the English of a problem kept for the account, the problem in the interface's
    /// language (#872).
    fn sync_summary_said(&self, account: Id, summary: String) -> String {
        let kept = self.sync_problems.iter().find(|(a, ..)| *a == account).map(|(.., lines)| lines.as_slice()).unwrap_or_default();
        kept.iter().find(|said| said.to_string() == summary).map_or(summary, problem_line)
    }

    /// Whether a run that holds the shared run state is under way: a Send/Receive (or the Inbox
    /// checked by itself) of a mail server, or a job of Microsoft Graph, with or without a stream
    /// of pieces. Nothing else that would take that state starts meanwhile ([`Self::start_sync`],
    /// the online archive's read, #1834 review).
    pub(crate) fn run_under_way(&self) -> bool {
        self.sync_rx.is_some() || self.graph_rx.is_some()
    }

    /// Whether a Send/Receive asked for now would be turned away as already running
    /// (`start_sync`): a run, or a job of Microsoft Graph, under way (one without a stream of
    /// pieces too; the Inbox checked by itself gives way), a run beside the first, or the send gate
    /// held. What offers to start one (Sign In Again, #971) isn't offered meanwhile.
    pub(crate) fn sync_would_wait(&self) -> bool {
        self.sync_rx.is_some() || (self.graph_rx.is_some() && !self.inbox_check.under_way()) || self.ews_extra_syncing() || self.send_gate.is_some()
    }

    /// Whether a job of Microsoft Graph is under way for an account.
    pub fn graph_running(&self) -> bool {
        self.graph_rx.is_some()
    }

    /// The account whose part of the Send/Receive is under way (or whose sign-in for it is).
    fn sync_running_account(&self) -> Option<Id> {
        let imap = self.sync_rx.as_ref().and(self.sync_run.as_ref()).map(|(account, ..)| *account);
        let graph = self.graph_rx.as_ref().map(|(account, ..)| *account);
        imap.or(graph).or_else(|| self.signing_in.as_ref().filter(|s| !s.graph && !s.favorites).map(|s| s.account))
    }

    /// The Send/Receive that waited is called off: a mark for a renewal after a refused token is
    /// kept only for the account whose run or renewal is still under way (its end lets go of it).
    /// One whose run was called off to go on, and now never does, may renew again next time.
    pub(crate) fn forget_retries_not_under_way(&mut self) {
        let running = self.sync_running_account();
        let renewing = self.signing_in.as_ref().map(|s| s.account);
        self.token_retried.retain(|a| Some(*a) == running || Some(*a) == renewing);
    }

    /// Skip: leave an account that waits its turn out of the run under way.
    fn skip_sync(&mut self, p: &Value) -> Result<Value, String> {
        use mailcraft_engine::cmd::sync_progress::RunState;
        let account = mailcraft_engine::p::u64(p, "account").ok_or_else(|| tl!("Say which account to skip").to_string())?;
        let name = self.session.mailbox.account(account).map(crate::nav::account_title).ok_or_else(|| tl!("There is no such account").to_string())?;
        let row = self.session.sync_progress.accounts.iter().find(|r| r.account == account).map(|r| r.state);
        if self.sync_running_account() == Some(account) || row == Some(RunState::Running) {
            return Err(i18n::fmt(tl!("{name} is being sent and received now. Use Stop."), &[("name", &name)]));
        }
        if !self.session.driver.round.skip(account) {
            return Err(i18n::fmt(tl!("{name} isn't waiting its turn in a Send/Receive"), &[("name", &name)]));
        }
        // (A run called off after a renewal that was to go on doesn't now: the next one may renew.)
        self.token_retried.remove(&account);
        self.session.sync_progress.skip(account);
        Ok(json!({"skipped": account}))
    }

    /// Whether a Send/Receive is running.
    pub fn syncing(&self) -> bool {
        // (The Inbox checked by itself is not one: it is quiet, #276.)
        self.sync_rx.is_some() || self.ews_extra_syncing() || (self.graph_pieces.is_some() && !self.inbox_check.under_way())
    }

    /// The server let `account`'s run in flight in: the password it went with is worth
    /// remembering (when the owner lets it be), at once, so that a run that has a problem later
    /// or is cut short by closing MailCraft keeps it all the same (#802). The system is asked
    /// once a run at most (a store that can't keep it is asked again by the next run, as it was
    /// by the end of one), not when it holds that password already (a round by itself comes
    /// every few minutes), and never after a piece of the run said a sign-in was refused: the
    /// end of such a run forgets it. Remembering switched on during the run counts from its
    /// next piece. Only the password the run went with, while it is still the one in memory: one
    /// typed since (in Account Settings, say) has not been tried, and the next run tries it.
    pub(crate) fn keep_accepted_password(&mut self, account: Id) {
        if self.sync_refused || self.sync_password_kept {
            return;
        }
        if let Some(sent) = self.sync_password.clone() {
            self.sync_password_kept = self.ui.remember_sign_in;
            self.keep_password_sent(account, &sent);
        }
    }

    /// [`Self::keep_password_sent`] for the outgoing server's own password (#1089).
    pub(crate) fn keep_outgoing_password_sent(&mut self, account: Id, sent: &str) {
        if self.outgoing_passwords.get(&account).map(|kept| &**kept) != Some(sent) {
            return;
        }
        self.older_passwords.remove(&(account, true));
        let Some(a) = self.session.mailbox.account(account).filter(|a| a.outgoing_own_sign_in) else { return };
        let key = Self::secret_key("smtp", a);
        if self.secret_cache.get(&key).map(|kept| &**kept) != Some(sent) {
            self.remember("smtp", account, sent);
        }
    }

    /// [`Self::keep_accepted_password`] for the password `sent` that a run of `account` went with
    /// (also a run beside the first, [`crate::ews_push_lane`]).
    pub(crate) fn keep_password_sent(&mut self, account: Id, sent: &str) {
        if self.passwords.get(&account).map(|kept| &**kept) != Some(sent) {
            return;
        }
        self.older_passwords.remove(&(account, false));
        let Some(key) = self.session.mailbox.account(account).map(|a| Self::secret_key("password", a)) else { return };
        if self.secret_cache.get(&key).map(|kept| &**kept) != Some(sent) {
            self.remember("password", account, sent);
        }
    }

    /// Take in what a Send/Receive has brought so far. It arrives in pieces (what was sent, what
    /// the server was told, then mail folder by folder, the Inbox first), each applied as it
    /// comes, so mail shows up while the rest is still on its way; the last piece ends the run.
    pub fn poll_sync(&mut self) {
        // What is waiting, taken in together, for as long as a frame can spare (#991): each time
        // reads the whole account and has the lists made again, whatever the pieces bring, and a
        // run with thousands of folders hands over a piece or more for each.
        let started = mailcraft_time::Stopwatch::start();
        let mut first = true;
        // (One quota for the first Exchange run and those beside it together: each piece taken in
        // has the lists made again.)
        let mut ews_frame = ews_mail::EwsFrame::new(self.ews_frame_budget);
        // (The first run has its turn at going first as each of those beside it has.)
        self.ews_turn = self.ews_turn.wrapping_add(1);
        if matches!(self.sync_rx, Some(MailRun::Ews { .. })) && self.ews_turn.is_multiple_of(self.ews_extra.len().saturating_add(1)) {
            self.poll_ews(&mut ews_frame);
            return self.poll_ews_extras(&mut ews_frame);
        }
        while std::mem::take(&mut first) || started.so_far() < SYNC_FRAME_BUDGET {
            // (The runs beside the first have their own pieces: [`ews_push_lane`].)
            self.poll_ews_extras(&mut ews_frame);
            // (A JMAP account's run has pieces of its own: [`jmap_mail`].)
            if matches!(self.sync_rx, Some(MailRun::Jmap { .. })) {
                return self.poll_jmap();
            }
            if matches!(self.sync_rx, Some(MailRun::Ews { .. })) {
                return self.poll_ews(&mut ews_frame);
            }
            let Some(MailRun::Imap { account: whose, opening, rx }) = &self.sync_rx else { return };
            // Another mailbox took the place of the one the run was for: its accounts are other
            // accounts, whatever their ids and addresses, and what the run brings is nobody's
            // (AU3-21). The run is called off; what it sent is found held at its file's next run.
            if *opening != self.session.openings() {
                log::info!("send/receive, account {whose}: the answer is for a mailbox that is no longer open; let go of");
                self.services.sync_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                (self.sync_rx, self.sync_run, self.sync_refused) = (None, None, false);
                self.sync_sign_in_over();
                self.sync_totals = Default::default();
                // Its accounts are other accounts: what the log said of the old ones isn't theirs.
                self.logged_problems = Default::default();
                return;
            }
            let piece = match rx.try_recv() {
                Ok(piece) => piece,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    log::warn!("send/receive: the run stopped without an answer (its thread ended early)");
                    let whose = *whose;
                    self.logged_problems.end_run(whose, "mail");
                    self.session.end_run_unfinished(whose);
                    self.session.sync_progress.end(whose, true);
                    self.sync_rx = None;
                    self.sync_totals = Default::default();
                    // A piece said the sign-in was turned down before it stopped (#1556): the
                    // password goes as at a run's end, so the next try asks again.
                    if std::mem::take(&mut self.sync_refused) {
                        self.forget_refused_sign_in(whose, false);
                    }
                    self.sync_sign_in_over();
                    self.note_pushed(whose);
                    self.session.sync_status = tl!("Send/Receive stopped unexpectedly").to_string();
                    return;
                }
            };
            // And the pieces that came after it, up to the last, while they bring little mail:
            // taking in what came is what takes the time.
            let mut new = piece.new_count();
            let mut pieces = vec![piece];
            while pieces.len() < mailcraft_engine::cmd::account::MAX_PIECES_TOGETHER
                && new < SYNC_BATCH_MESSAGES
                && pieces.last().is_some_and(|piece| piece.partial)
                && let Ok(piece) = rx.try_recv()
            {
                new = new.saturating_add(piece.new_count());
                pieces.push(piece);
            }
            let account = pieces.first().map_or(*whose, |piece| piece.account);
            let last = pieces.last().is_some_and(|piece| !piece.partial);
            let downloading = pieces.iter().any(|piece| !piece.folders.is_empty());
            let signed_in = pieces.iter().any(|piece| piece.step.as_ref().is_some_and(|step| step.stage.signed_in()));
            // (Pieces of a run for the sign-in the account had before, its address, user name or
            // server edited while the run was under way, say nothing of its sign-in now.)
            let ours =
                self.runs_sign_in(account)
                    && self.session.mailbox.account(account).is_some_and(|a| {
                        pieces.iter().all(|piece| piece.email.is_empty() || a.email.trim().eq_ignore_ascii_case(piece.email.trim()))
                    });
            let refused = ours && pieces.iter().any(mailcraft_host::imap::sign_in_refused);
            self.sync_refused |= refused;
            // Said as soon as it is known, even when the run ends without its last piece (#1556).
            // (Not of an access token this program can renew: it ran out, and the owner has
            // nothing to do. The renewal says so when the provider turns that down too.)
            // (The outgoing server's refusal of a sign-in of its own is said apart, for only that
            // password is forgotten; the account has one to give again all the same.)
            let (own_outgoing, only_sends) =
                self.session.mailbox.account(account).map_or((false, false), |a| (a.outgoing_own_sign_in, a.incoming.is_none()));
            let outgoing_refused = ours
                && own_outgoing
                && (self.sync_totals.smtp_auth_refused == Some(true) || pieces.iter().any(|piece| piece.smtp_auth_refused == Some(true)));
            // (Nor of a password with another at hand to go on with: one the owner gave since, which
            // hasn't been tried, or the one from before, which no server called wrong.)
            let used = self.sync_password.as_deref();
            let another = self.password_typed_since(account, used) || self.gives_password_back(account, false, used);
            let used = self.sync_outgoing_password.as_ref().map(|(_, used)| &**used);
            let outgoing_another = used.zip(self.outgoing_passwords.get(&account)).is_some_and(|(used, now)| **now != *used)
                || self.gives_password_back(account, true, used);
            if (refused && !another && !self.token_may_be_renewed(account)) || (outgoing_refused && !outgoing_another) {
                self.note_sign_in_needed(account, true);
            }
            if signed_in {
                self.keep_accepted_password(account);
            }
            // The server let the run in: the sign-in went through (#1556). For an account that only
            // sends, that is the outgoing server; and not while mail waits for want of its password.
            let let_in = signed_in || (only_sends && pieces.iter().any(|piece| piece.smtp_signed_in == Some(true)));
            if let_in && ours && !self.sync_refused && !outgoing_refused && !self.sync_outbox_left {
                self.note_sign_in_needed(account, false);
            }
            for piece in &pieces {
                self.note_said_problems(account, piece.problems(), false);
            }
            match mailcraft_engine::cmd::account::apply_sync_parts(&mut self.session, &mut self.sync_totals, pieces) {
                // New mail doesn't ask the taskbar for attention: KDE and Windows keep the button lit
                // until the window is clicked, and a first download lit it all day. System
                // notifications (R7.1) are how new mail is announced; reminders still ask.
                Ok(answer) => {
                    // Mail whose rules waited for time to read it, acted on now (`alerts`).
                    crate::alerts::downloaded(self, &answer);
                    // What the engine added after taking it in (a snooze given up): the run's
                    // own problems did not include it, and the owner is to be told.
                    let said: Vec<String> =
                        answer["said"].as_array().map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                    if !said.is_empty() {
                        self.note_sync_problems(account, &said, false);
                    }
                }
                Err(e) => {
                    self.status(e.to_string());
                    self.session.driver.sending.doubted();
                }
            }
            // Once it brings mail down, the run has told the server what there was to tell: what
            // waits beyond what waits at this moment was done here since.
            if downloading && let Some((whose, None, false, quiet)) = self.sync_run {
                self.sync_run = Some((whose, Some(self.waiting_to_go(whose)), false, quiet));
            }
            if !last {
                continue;
            }
            // The run is over.
            self.logged_problems.end_run(account, "mail");
            self.sync_rx = None;
            // What it sent is filed, and what it didn't is known not to have gone (AU3-26).
            self.session.send_run_answered(account);
            // Called off so that what the owner did could go out: the next run starts at once,
            // tells the server first, and carries on bringing mail down.
            let run = self.sync_run.take();
            let called_off = matches!(run, Some((_, _, true, _)));
            if let Some((whose, _, true, quiet)) = run {
                self.session.driver.round.queue.push_front((whose, quiet));
            }
            let quiet = run.is_none_or(|(_, _, _, quiet)| quiet);
            // (Only this account's run ends the one retry it had: another account's leaves it,
            // #1844 review. A run called off to go on at once keeps it: the run that goes on is
            // the same Send/Receive, and a second refusal there waits for the next one.)
            let retried = if called_off { self.token_retried.contains(&account) } else { self.token_retried.remove(&account) };
            let totals = std::mem::take(&mut self.sync_totals);
            // The owner asked for this one, and is asked in turn.
            if !quiet && self.session.password_question(account).is_some() {
                let asks = self.password_ask_again.get_or_insert_default();
                asks.retain(|a| *a != account);
                asks.push_back(account);
            }
            let own_outgoing = self.session.mailbox.account(account).is_some_and(|a| a.outgoing_own_sign_in);
            let refused = std::mem::take(&mut self.sync_refused);
            let verdict = mailcraft_host::imap::Verdict::of(refused, &totals, own_outgoing);
            // The outgoing password is kept once that server took it (#1089), even when the run
            // was called off later: a run whose SMTP sign-in never happened proves nothing,
            // whatever the incoming server did. Only for the sign-in the run used: one whose name
            // changed while it was under way is another's (`smtp_key`).
            let smtp_key = self.session.mailbox.account(account).map(|a| Self::secret_key("smtp", a));
            if verdict.keep_outgoing
                && let Some((key, sent)) = self.sync_outgoing_password.clone()
                && smtp_key.as_ref() == Some(&key)
            {
                self.keep_outgoing_password_sent(account, &sent);
            }
            // A refusal of the outgoing server's own password forgets that one (#1089): only the
            // password that run used, for the sign-in it used; one saved in Account Settings while
            // it was under way is newer and is kept.
            if verdict.forget_outgoing
                && let Some((key, used)) = self.sync_outgoing_password.clone()
                && smtp_key.as_ref() == Some(&key)
            {
                self.forget_wrong_password(account, true, &used);
            }
            if refused {
                // Forget the password so the next try asks again, and the access token so the next
                // try renews it. (The token is kept for a run called off to go on after this
                // Send/Receive's one renewal: the run that goes on uses it rather than renewing a
                // second time, #1844 review.)
                if verdict.forget {
                    self.forget_refused_sign_in(account, called_off && retried);
                }
            } else if totals.errors.is_empty() {
                // It went through: this password is worth remembering, if no piece said so before.
                if verdict.keep {
                    self.keep_accepted_password(account);
                }
                // And nothing is left of the last run's problems.
                self.note_sync_problems(account, &[], true);
            }
            self.sync_sign_in_over();
            self.sync_outgoing_password = None;
            // Mail left in the Outbox for want of the outgoing password is said once, among the
            // account's problems, however many quiet runs leave it there (#1089).
            if std::mem::take(&mut self.sync_outbox_left) {
                let line = tl!("Mail in the Outbox waits: the outgoing server's password is needed. Use Send/Receive.").to_string();
                if !self.account_problem_lines(account).contains(&line) {
                    self.keep_sync_problems(account, std::slice::from_ref(&line));
                }
            }
            self.say_sign_in_troubles(account);
            let summary = self.sync_summary_said(account, totals.summary_in(i18n::current()));
            self.status(summary);
            self.note_pushed(account);
            self.graph_switch_after_sync(account, totals.failed() && !totals.stopped && !called_off);
            // (Not after the owner stopped the run.)
            if refused && !retried && !called_off && !totals.stopped {
                self.retry_refused_token(account, quiet);
            }
            return;
        }
    }

    /// A run of `account` was turned down (its piece that said so marked the account, where the
    /// owner has to sign in for it): the password it went with is forgotten so the next try asks
    /// again ([`Self::forget_wrong_password`]: never one typed since), and the access token so the
    /// next try renews it (the refresh token stays for that). Only while the account still signs in
    /// as the run did ([`Self::runs_sign_in`]): one edited since keeps the password and the mark it
    /// has, which the refusal said nothing of. (`keep_token` keeps the access token: a run called off
    /// after its one renewal goes on with it.)
    fn forget_refused_sign_in(&mut self, account: Id, keep_token: bool) {
        if !self.runs_sign_in(account) {
            log::info!("send/receive: the sign-in turned down was the one the account had before an edit; nothing forgotten");
            return;
        }
        if let Some(used) = self.sync_password.clone() {
            self.forget_wrong_password(account, false, &used);
        }
        if !keep_token && let Some(tokens) = self.tokens.get_mut(&account) {
            tokens.access.clear();
        }
    }

    /// Open a file by path (the command line, the system's Open With): a mailbox opens, a
    /// message, calendar or contact file is imported, anything else is attached to the message
    /// being written. A failure shows in the status bar. (A file let go over a window:
    /// [`let_go`](Self::let_go).)
    pub fn open_path(&mut self, path: &str) {
        // Handed over while the mailbox opens: opened once it is.
        if opening::queue(self, path) {
            return;
        }
        files::dropped_path(self, path);
    }

    /// A file let go over a window ([`files::let_go`]): `writing` is the message being written
    /// that window shows, if any; a picture goes into its text when it is in HTML.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn let_go(&mut self, path: &str, writing: Option<u64>) {
        if opening::queue(self, path) {
            return;
        }
        files::let_go(self, path, writing);
    }

    /// Open what the system handed MailCraft (the command line, a later start, the Finder): a
    /// `mailto:` link starts a new message, a message file opens read-only in a window of its own
    /// (filed nowhere until the owner says so: Move to Folder, #515), a calendar or contact file is imported only
    /// once the owner says so, what another program shared starts a new message (#3374), and a
    /// mailbox or a folder of mail as [`open_path`](Self::open_path).
    pub fn open_from_system(&mut self, what: &str) {
        // Nothing is opened while MailCraft's data is being removed.
        if self.data_removal.is_some() {
            self.status(tl!("MailCraft's data is being removed"));
            return;
        }
        // Handed over while the mailbox opens: opened once it is.
        if opening::queue(self, what) {
            return;
        }
        files::from_system(self, what);
    }

    /// `n` things the system handed over were no mail link and no file MailCraft opens, and were
    /// left alone: the status bar says so.
    pub fn note_left_alone(&mut self, n: usize) {
        if n > 0 {
            self.status(tln!(
                n,
                "MailCraft was started with {n} thing that isn't a mail link or a file it opens: it was left alone",
                "MailCraft was started with {n} things that aren't mail links or files it opens: they were left alone"
            ));
        }
    }

    pub fn status(&mut self, s: impl Into<String>) {
        // (Where a file is stays out of what the window says, its name stays in it.)
        self.status_msg = Some((file_names::names_only(&s.into()), now_ms()));
    }

    /// Run a command the owner asked for that may well be refused, with another way to go when it
    /// is (a window of its own where there are none, say): a refusal is nobody's business, and
    /// the status bar and the message box stay as they were.
    pub(crate) fn run_or_else(&mut self, id: &str, params: Value) -> Result<Value, String> {
        let (said, refused) = (self.status_msg.clone(), self.refused.clone());
        let r = self.run(id, params);
        if r.is_err() {
            (self.status_msg, self.refused) = (said, refused);
        }
        r
    }

    /// What the computer refused when documents kept beside the mailbox were let go of (#2816),
    /// found by the engine's documents thread after the command that asked had answered, goes in
    /// the Send/Receive problems (the status bar's link and Send/Receive Progress) under a name of
    /// its own: no message box, which is for what the owner has just done by hand, and nothing
    /// Send/Receive writes over. At most [`MAX_REFUSED_SHOWN`] folders are named, however the
    /// refusals arrive, and the rest are counted. Whether that thread was still busy when it
    /// was asked: it may record a refusal after this, so the window is to look again.
    pub(crate) fn note_refused_documents(&mut self) -> Noted {
        #[cfg(not(target_arch = "wasm32"))]
        let busy = mailcraft_engine::dav_raw::busy();
        #[cfg(target_arch = "wasm32")]
        let busy = false;
        let found = self.session.take_refused_documents();
        let report = &mut self.refused_docs;
        let before = (report.named.len(), report.more.len());
        for refused in found.named.into_iter().chain(found.more) {
            // Already in the engine's one spelling (under the mailbox's place): kept as it is.
            let folder = refused.folder;
            if report.named.iter().any(|(named, _)| *named == folder) || report.more.contains(&folder) {
                continue;
            }
            if report.named.len() < MAX_REFUSED_SHOWN {
                report.named.push((folder, refused.said));
            } else if report.more.len() < MAX_REFUSED_COUNTED {
                report.more.insert(folder);
            }
        }
        let added = (report.named.len(), report.more.len()) != before;
        #[cfg(not(target_arch = "wasm32"))]
        let content = report.named.iter().any(|(folder, _)| mailcraft_engine::store::is_content_folder(folder));
        #[cfg(target_arch = "wasm32")]
        let content = false;
        if added {
            let mut lines: Vec<String> = report.named.iter().map(|(_, said)| said.clone()).collect();
            if !report.more.is_empty() {
                lines.push(self.session.refused_documents_more(report.more.len()));
            }
            self.sync_problems.retain(|(a, ..)| *a != REFUSED_DOCUMENTS);
            self.keep_sync_problems(REFUSED_DOCUMENTS, &lines);
            if let Some((_, name, ..)) = self.sync_problems.iter_mut().find(|(a, ..)| *a == REFUSED_DOCUMENTS) {
                *name = if content { tl!("Folders beside the mailbox") } else { tl!("Calendar and contacts documents") }.to_string();
            }
        }
        Noted { busy, added }
    }

    /// A mailbox opened afresh starts with none of the last one's refusals.
    fn forget_refused_documents(&mut self) {
        self.refused_docs = RefusedReport::default();
        self.sync_problems.retain(|(a, ..)| *a != REFUSED_DOCUMENTS);
        self.forget_dav_said();
    }

    /// The message box for what the owner did by hand and was refused (#152), once the frame is
    /// laid out: only when nothing else is asking the owner anything (a dialog that ran the
    /// command and stays open says what went wrong itself).
    fn refusal(&mut self) {
        let Some(text) = self.refused.take() else { return };
        if self.dialog.is_none() {
            self.set_dialog(Some(dialogs::Dialog::Refused { text }));
        }
    }

    /// The name of what is in view, for the window title.
    pub fn title_stem(&self) -> String {
        use mailcraft_engine::Module;
        let account = self
            .session
            .mailbox
            .folder(self.session.view.folder)
            .and_then(|f| self.session.mailbox.account(f.account))
            .filter(|_| !self.ui.private_titles)
            .map(crate::nav::account_title);
        match self.session.view.module {
            // (A folder of the owner's own has a name of the owner's own.)
            Module::Mail if self.ui.private_titles => tl!("Mail").to_string(),
            Module::Mail => {
                // Every account's Inbox and the like (#625): no one account's.
                if let Some(kind) = mailcraft_engine::unified::of(&self.session) {
                    return crate::nav::unified_name(kind).to_string();
                }
                let folder = self.session.mailbox.folder(self.session.view.folder).map_or(tl!("Mail"), crate::nav::folder_name);
                match account.filter(|a| !a.is_empty()) {
                    Some(a) => i18n::fmt(tl!("{folder} - {mailbox}"), &[("folder", folder), ("mailbox", &a)]),
                    None => folder.to_string(),
                }
            }
            m => tl!(m.label()).to_string(),
        }
    }

    /// The interface language: the owner's choice (`ui.json`'s `language`), with the system's
    /// locale for Automatic.
    pub fn language(&self) -> i18n::Lang {
        i18n::Lang::from_pref(&self.ui.language, self.services.system_locale.as_deref())
    }

    /// Put the interface language in force: the window's text, the engine's, and the host's
    /// (`<html lang>` in the browser) when it changed; its dates written the way of the system's
    /// region, and the clock and first day of the week the owner never chose theirs (#978).
    fn apply_language(&mut self) {
        let lang = self.language();
        let region = self.services.system_time_locale.as_deref().and_then(mailcraft_i18n::date::region_of);
        i18n::set_current(lang);
        i18n::set_region(region);
        self.session.interface_language = lang;
        if self.session.date_region.as_deref() != region {
            self.session.date_region = region.map(str::to_string);
        }
        self.session.prefs.follow_conventions(lang.conventions_in(region));
        if self.applied_language != Some(lang) {
            self.applied_language = Some(lang);
            if let Some(tell) = &self.services.on_language {
                tell(lang.code());
            }
        }
    }

    /// Per-frame logic before layout: control requests, screenshots, background results, file
    /// drops, saving.
    pub fn logic(&mut self, ctx: &egui::Context) {
        self.logic_began = now_ms();
        agent_gate::begin(self, now_ms());
        self.track_choice();
        swipe::observe_cancelled(ctx);
        attachment_preview::poll(self, ctx);
        // One-click unsubscribes go one at a time, whatever message is shown (#1207).
        reading::unsubscribe::poll(self);
        self.apply_language();
        // The system's authorities for mail, once the host has read them: what was checked
        // without them is checked again (#30).
        if let Some(rx) = &self.trust_anchors_arriving {
            match rx.try_recv() {
                Ok(ders) => {
                    self.session.set_trust_anchors(&ders);
                    self.trust_anchors_arriving = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.trust_anchors_arriving = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        // A GIF that has come takes the place of the still frame pasted for it.
        web_gif::poll(self);
        // Check the mailbox before running its rules on the first frame. Check again after
        // control requests below, since a request can open another mailbox in this frame.
        if self.opening.is_none() {
            self.drop_secrets_if_replaced();
        }
        // Rules waiting for time to read mail have their say a period's worth at a time, with or
        // without Send/Receive; the window comes back for the rest. Wait for server confirmation
        // ([`unconfirmed`]) and stop once MailCraft's local data has been removed.
        if !self.unconfirmed && !self.data_removed {
            let alerted = self.session.rules_tick();
            if !alerted.is_empty() {
                crate::alerts::downloaded(self, &serde_json::json!({ "alerts": alerted }));
            }
            if self.session.rules_still_waiting {
                ctx.request_repaint_after(self.session.rule_period);
            }
        }
        self.tick_signature_checks(ctx);
        // One row's Digital signature a frame (#30); one left over asks for the next frame.
        self.row_checks_left = 1;
        if std::mem::take(&mut self.row_checks_wanted) {
            ctx.request_repaint();
        }
        // A .pst import whose window went while it read (closed, or another dialog put in its
        // place) has stopped: what came in is one step to undo, and Undo is free again.
        if self.session.importing_pst() && !matches!(&self.dialog, Some(dialogs::Dialog::ImportPst(d)) if d.is_importing()) {
            mailcraft_engine::import_pst::end_staged(&mut self.session);
        }
        // A .pst import takes in what its reader has sent here, in the logic and not in the
        // dialog's frame: the toolkit runs the logic when the window is hidden or minimised and
        // paints nothing, and a batch waiting for a frame would stop the reader (#815).
        if let Some(dialogs::Dialog::ImportPst(mut d)) = self.dialog.take_if(|d| matches!(d, dialogs::Dialog::ImportPst(d) if d.is_importing())) {
            d.pump(self, ctx);
            if self.dialog.is_none() {
                self.set_dialog(Some(dialogs::Dialog::ImportPst(d)));
            }
        }
        // A signature closed before its editor took the keyboard back (Escape, `signature.close`)
        // leaves nothing for the next one opened (#580).
        if self.session.signature_edit.is_none() {
            self.signature_focus_wanted = false;
        }
        // Han characters in the shapes of the interface's language (#1870, #3358: Japanese,
        // Chinese, Korean; else the system's locale), from the first frame and whenever the
        // language changes.
        let region = theme::Cjk::wanted(self.language(), self.services.system_locale.as_deref());
        if self.styled {
            theme::set_cjk_preferred(ctx, region);
        } else {
            theme::install_fonts_preferring(ctx, region);
            // Mod with -, = and 0 would also scale the whole window; interface size is in Options.
            ctx.options_mut(|o| o.zoom_with_keyboard = false);
            // On macOS Command+Q goes through the native Quit menu item. On other desktop
            // platforms Ctrl+Q marks mail as read (#2720).
            ctx.options_mut(|o| o.quit_shortcuts.clear());
            // A wheel notch arrives as one line, which egui makes 40 points on the desktop: not
            // two lines of text, half a message row (#1513). Three lines, as other programs
            // scroll. A touchpad's points are multiplied on Linux and the BSDs by `touchpad`; the browser keeps egui's own.
            // lean: fixed step; read the desktop's wheel setting (lines per notch) if asked for.
            if !cfg!(target_arch = "wasm32") {
                ctx.options_mut(|o| o.input_options.line_scroll_speed = 56.0);
            }
            self.styled = true;
        }
        // Settled from the main window's input, so every window has the same theme.
        let preference = self.ui.theme.preference(theme::main_system_theme(ctx));
        let choice = theme::ThemeChoice {
            appearance: self.ui.theme,
            accent: self.ui.accent,
            custom: self.ui.custom_accent,
            high_contrast: self.ui.high_contrast,
            dark_style: self.ui.dark_style,
        };
        if self.applied_theme != Some((preference, choice)) {
            theme::apply(ctx, preference, &choice);
            self.applied_theme = Some((preference, choice));
            // (In case a theme ever sets them: its styles are told again whether animations play.)
            self.motion.applied = None;
        }
        let plays = self.motion.plays(self.ui.animations, ctx.input(|i| i.time), self.services.animations_enabled.as_deref());
        let plays = software::animations_play(self.ui.animations, plays, software::is_software());
        self.motion.apply(ctx, plays);
        let zoom = self.ui.interface_size.zoom_factor();
        if ctx.zoom_factor() != zoom {
            ctx.set_zoom_factor(zoom);
        }
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        windows::remember_identity(ctx, self.services.window_identity.as_ref());
        // Waiting for the mailbox: nothing else happens.
        if self.opening.is_some() {
            opening::logic(self, ctx);
            return;
        }
        opening::after(self, ctx);
        // Before a calendar run is started or taken in below: its times go by the new clock, and
        // nothing is drawn while the window is minimized.
        self.follow_zone();
        // The conversations (#795), which the message list and the reading pane look a message's
        // up in: worked out on the first frame over the mailbox, rather than at the first click
        // or the first list in conversation view, and kept through the changes that don't
        // regroup them (`mailcraft_engine::conversations`).
        if self.session.prepare_conversations() {
            ctx.request_repaint();
        }
        // Before anything can start or end a Send/Receive in this frame ([`alerts`]).
        alerts::tick(self, ctx);
        self.drain_control(ctx);
        // An agent's question nobody answered in time is a no, minimized or not.
        agent_gate::tick(self, ctx);
        // What is kept to show things again quickly goes once the window has been out of sight a while.
        out_of_sight::tick(self, ctx);
        agent_gate::out_of_sight(self, ctx);
        // A window given back by the system while the main window is minimized.
        windows::wake(self, ctx);
        control::trail(self, ctx);
        self.poll_sign_in();
        self.poll_revoking();
        self.poll_ending_sessions();
        // A sign-in for an account that is being set up has nobody waiting for it once that dialog
        // is gone, however it went (a script closing it, say): the host is told to stop.
        if self.signing_in.as_ref().is_some_and(|s| s.account == 0) && !matches!(&self.dialog, Some(d) if d.name() == "account") {
            let _ = self.execute("ui.cancelSignIn", json!({}));
            self.session.sync_status.clear();
        }
        // An administrator's approval that was waited for ([`approval`]).
        self.poll_admin_consent();
        self.sweep_admin_consent();
        self.drop_secrets_if_replaced();
        self.private_settings_tick();
        // The mailbox the window started with: secrets kept the old way are filed under its servers.
        self.secrets_tick();
        self.poll_graph();
        self.drive_fetch();
        // Agents' reads of messages that were only a preview here, once those are downloaded.
        self.poll_agent_reads();
        self.offline_tick();
        self.drive_server_search();
        if self.server_searching.busy() {
            crate::software::repaint_after(ctx, std::time::Duration::from_millis(200));
        }
        if self.fetching.busy() || self.session.driver.fetch.held.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        // The pieces of a Graph mail run come without waking the window: it looks again soon.
        if self.graph_pieces.is_some() {
            crate::software::repaint_after(ctx, std::time::Duration::from_millis(150));
        }
        self.take_in_sync_answers(now_ms());
        self.poll_auto_replies();
        self.poll_calendar_check();
        self.poll_free_busy();
        self.poll_resolving();
        self.poll_address_book(ctx);
        self.poll_sync();
        // Exchange pieces left waiting for the next frame's time: no wake-up would come for them.
        if std::mem::take(&mut self.ews_more) {
            ctx.request_repaint();
        }
        // (Before any other run can start: a shared mailbox being added goes first.)
        // Once MailCraft's data is removed nothing starts by itself any more: no Send/Receive,
        // no calendar run, no check for a new version (#177).
        if !self.data_removed {
            self.shared_check_tick();
        }
        self.check_secret_store();
        // The host's threads' calls on the window (the desktop's platform).
        if self.services.serve_platform() {
            // A full batch: more may be waiting, and nothing else may bring another frame.
            ctx.request_repaint();
        }
        security::tick(self, ctx.input(|i| i.viewport().focused.unwrap_or(true)));
        self.poll_data_removal();
        self.data_removal_tick();
        mailbox_encryption::poll(self, ctx);
        if !self.data_removed {
            // Whether a new version is out, when the owner wants that known ([`updates`]).
            self.updates_tick(ctx);
            self.feeds_tick();
            self.auto_sync();
            // The online archive whose folder is on screen, however it got there (#1818).
            self.archive_tick();
            // An Exchange server account's folder on screen, read by itself ([`ews_folder_look`]).
            self.folder_look_tick();
            // The Inbox by itself every minute, between rounds (#276).
            self.inbox_check_tick();
            // New mail the moment it arrives, where the server says so (#276).
            self.idle_tick();
            // The calendar by itself, between Send/Receive runs ([`calendar_sync`]).
            self.calendar_tick(ctx);
            // The calendars subscribed to, when they are due ([`subscribed`]).
            self.subscribed_tick();
            // An Exchange server account's calendar for the days the owner went to (#1274).
            self.ews_calendar_tick(ctx);
            // The calendars of a calendar server, when they are due ([`dav_job`]).
            self.dav_tick();
            if let Some(left) = self.dav_due_in() {
                ctx.request_repaint_after(left);
            }
            // The tasks by themselves, after the calendar ([`task_sync`]).
            self.tasks_tick(ctx);
            self.gkeep_tick(ctx);
            // The rules on the servers by themselves, after the tasks ([`rule_sync`]).
            self.rules_tick(ctx);
            // The categories' changes, after the rules ([`category_sync`]).
            self.categories_tick(ctx);
            // The automatic replies, read now and then so that the status bar can say they are on.
            self.auto_replies_tick(ctx);
            // Whether an IMAP account's categories go to its server ([`categories_on_server`]).
            self.categories_question_tick();
            // Whether changes go to an account's calendar and contacts servers ([`dav_settings`]).
            self.dav_question_tick();
            self.dav_said_tick();
        }
        // Snoozed mail whose Return time has come (#949).
        self.snooze_tick(ctx);
        // Follow-up reminders that are due, or answered (#948).
        self.follow_up_tick();
        // A message in the reading pane marked read once File › Options' seconds are up (#1757).
        self.read_delay_tick(ctx);
        reminders::tick(self, ctx);
        // What was done in the Reminders window, which has passes of its own (#771).
        reminders::carry_out(self, ctx);
        if std::mem::take(&mut self.offer_setup) && self.dialog.is_none() && self.needs_setup() {
            let dialog = dialogs::Dialog::open("account", self, &json!({}));
            self.set_dialog(dialog);
        }
        self.poll_graph_switch_copy();
        self.tick_graph_switch();
        let _ = files::poll(self);
        files::drain_inbox(self);
        opening::poll_ahead(self, ctx);
        files::ask_next(self);
        self.autosave_tick(ctx);
        self.draft_autosave_tick(ctx);
        self.collect_screenshots();
        self.issue_screenshots(ctx);
        let waiting =
            self.sync_rx.is_some() || self.graph_rx.is_some() || self.signing_in.is_some() || self.approving() || self.graph_switch_copy.is_some();
        if !self.synthetic.is_empty() || waiting || !self.session.driver.round.queue.is_empty() {
            crate::software::repaint_after(ctx, std::time::Duration::from_millis(100));
        } else if self.session.driver.auto_sync()
            && self.services.can_sync()
            && self.session.prefs.sync_minutes > 0
            && !self.server_accounts().is_empty()
        {
            // Nothing is happening: look again in a while, in case a Send/Receive round is due or
            // something waits to go out.
            ctx.request_repaint_after(std::time::Duration::from_millis(1_500));
        }
        let signatures = self.ui.backstage && self.ui.backstage_page == "signatures";
        if std::mem::replace(&mut self.signatures_shown, signatures) && !signatures {
            self.leave_signature();
        }
        // The one place where File having closed or changed page is seen, however it did.
        if !(self.ui.backstage && self.ui.backstage_page == "options") {
            self.keep_date_format();
        }
        #[cfg(not(target_arch = "wasm32"))]
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            // A message dragged out and let go back over the window: its file is gone, nothing to do.
            if drag_out::is_ours(f.path()) {
                continue;
            }
            // A file let go over the window is the owner's doing.
            self.by_hand = true;
            let path = f.path().to_string_lossy().to_string();
            // A picture dropped on File › Signatures goes into the signature open there.
            if signatures && self.session.signature_edit.is_some() {
                signatures::add_picture(self, json!({"path": path}));
            } else {
                // The message the main window writes: the reading pane's, or, where the windows
                // are inside it, the one in front (those of the system take their own:
                // `windows`). Asked for each file: a mailbox let go with them changes it.
                let writing = if ctx.embed_viewports() { windows::compose_window::target(self) } else { windows::compose_window::pane_compose(self) };
                self.let_go(&path, writing);
            }
        }
        self.by_hand = false;
        self.report_dirty();
        // A print job on its way is heard from here, which runs while the window is minimised
        // too, whatever dialog is on top; last, so that nothing else the logic says this frame
        // takes the place of its report.
        printing::tick(self, ctx);
    }

    /// Take what is typed in the Date format field, if it can be used and the format wasn't
    /// changed from elsewhere meanwhile; else it is let go of (#2868). A host calls it before it
    /// writes the settings for the last time.
    pub fn keep_date_format(&mut self) {
        if let Some((draft, over)) = self.date_format_draft.take()
            && draft != over
            && over == self.session.prefs.list_date_format
            && mailcraft_engine::date_format::DateFormat::parse(&draft).is_ok()
        {
            let _ = self.run("file.options", json!({"listDateFormat": draft}));
        }
    }

    /// Keep what was changed in the signature open in File › Signatures, and close it. One that
    /// can't be kept brings the page back first, saying why (#1652).
    fn leave_signature(&mut self) {
        self.signature_note = None;
        self.signature_focus_wanted = false;
        if let Err(why) = self.keep_signature() {
            if self.hold_signature(false) {
                self.signatures_shown = true;
                let text = i18n::fmt(tl!("The signature couldn't be saved: {why}. Leave this page again to discard its changes."), &[("why", &why)]);
                signatures::refuse(self, text);
                return;
            }
            self.status(why);
        }
        let _ = self.execute("signature.close", json!({"discard": true}));
    }

    /// Bring File › Signatures back with the signature that couldn't be kept still open: `false`
    /// when that was done already for what it is now, so the owner has been told what closing the
    /// window (`closing`), or leaving the page, does to it.
    fn hold_signature(&mut self, closing: bool) -> bool {
        let now =
            self.session.signature_edit.as_ref().map(|e| SignatureHeld { closing, signature: e.signature.clone(), text: e.body.text().clone() });
        if now.is_none() || self.signature_held == now {
            return false;
        }
        self.signature_held = now;
        self.ui.backstage = true;
        self.ui.backstage_page = "signatures".into();
        true
    }

    /// Put what was changed in the signature open in File › Signatures back in the mailbox,
    /// leaving it open. `Err` says why it couldn't be.
    fn keep_signature(&mut self) -> Result<(), String> {
        // A name still being typed is kept, as a change in the signature is (#1651).
        signatures::finish_rename(self, true);
        if self.session.signature_edit.as_ref().is_some_and(|e| e.dirty) {
            self.execute("signature.save", json!({})).map_err(|e| self.refusal_said(&e))?;
        }
        self.signature_held = None;
        Ok(())
    }

    /// Tell the host whether there are unsaved changes ([`Services::on_dirty`]).
    fn report_dirty(&self) {
        if let Some(f) = &self.services.on_dirty {
            // (A message being written keeps its changes to itself until it is saved to Drafts.)
            f((self.session.dirty && self.session.rev() != self.saved_rev) || self.session.all_composing().any(|c| c.dirty || c.begun.is_some()));
        }
    }

    /// Save a moment after the last change: to the mailbox file on the desktop (through the
    /// host's background saver when it has one, so the window never waits for the disk), to the
    /// host's storage in the browser. A failure shows in the status bar and is tried again later.
    /// Every message being written that has changes, the ones in windows, put aside or in the
    /// reading pane, is saved to Drafts every five minutes, for every kind of account, as Save
    /// Draft saves it (#286): a Microsoft or Exchange account's goes up to its server with the
    /// next Send/Receive (R3.4.1), another's is kept in Drafts here. The clock is the session's.
    /// It is saved as the owner's Save Draft is, which leaves what is written in it as it was: a
    /// message an agent is writing doesn't become the owner's by being saved (#577).
    pub(crate) fn draft_autosave_tick(&mut self, ctx: &egui::Context) {
        // While the owner is asked whether to save a message (Unsaved Message, a window's own
        // question, an agent's question), nothing is saved behind the answer: once it is given,
        // a save that is due comes at once. (An agent's goes by itself, and comes after such a save:
        // [`agent_gate`].)
        let asked = matches!(self.dialog, Some(dialogs::Dialog::DiscardDraft { .. })) || self.windows.asks() || !self.asking.is_empty();
        if !asked && let Some(left) = self.save_due_drafts() {
            ctx.request_repaint_after(std::time::Duration::from_secs(left));
        }
    }

    /// Save those messages when five minutes have gone by, and those that waited for a look at their keys; in how
    /// many seconds to come back.
    pub(crate) fn save_due_drafts(&mut self) -> Option<u64> {
        const EVERY_SECS: i64 = 5 * 60;
        let due: Vec<u64> = self.session.all_composing().filter(|c| c.dirty || c.begun.is_some()).map(|c| c.id).collect();
        if due.is_empty() {
            // The five minutes start again with the next change.
            self.draft_saved_at = None;
            self.drafts_waiting.clear();
            return None;
        }
        let now = self.session.now();
        let waited = now.saturating_sub(*self.draft_saved_at.get_or_insert(now));
        let now_due = !(0..EVERY_SECS).contains(&waited);
        let left = (!now_due).then(|| u64::try_from(EVERY_SECS.saturating_sub(waited)).unwrap_or(1).max(1));
        if !now_due && self.drafts_waiting.is_empty() {
            return left;
        }
        let waiting = std::mem::take(&mut self.drafts_waiting);
        if now_due {
            self.draft_saved_at = Some(now);
        }
        for compose in due.into_iter().filter(|c| now_due || waiting.contains(c)) {
            // (Not five minutes later: what is written would be in memory alone for as long. A look that
            // ends draws the window; for one that is given up on it is drawn every ten seconds.)
            if mailcraft_engine::cmd::encrypting::save_waits(&self.session, compose) {
                self.drafts_waiting.push(compose);
                continue;
            }
            // (No command: no agent or script can save one in the background, #286. One that
            // was no draft before leaves Drafts again with Don't Save.)
            if let Err(e) = self.session.save_in_background(compose) {
                log::info!("a message being written couldn't be saved to Drafts by itself: {e}");
            }
        }
        if self.drafts_waiting.is_empty() { left } else { Some(10) }
    }

    fn autosave_tick(&mut self, ctx: &egui::Context) {
        // How far the saver has got is looked at before what it reports: when it has nothing
        // left, whatever it wrote is among the reports read next.
        if let Some(saver) = &self.services.saver {
            self.save_progress = saver.progress();
            // The saver wakes the window when a state is written; how far it has got in between
            // is looked at a few times a second.
            if self.save_progress.is_some() {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
        let saved_before = self.saved_rev;
        let failed = self.collect_saves();
        // A Send/Receive whose "sending" marks were waiting to be written goes now, or not at all.
        self.send_gate_tick(failed.as_deref());
        if self.saved_rev > saved_before {
            // Saving works again: closing waits for it again.
            self.close_anyway = false;
        }
        let free = self.save_progress.is_none();
        if let Some(e) = &failed {
            // Closing waited for a save that failed: the window stays open (the status bar says
            // why) rather than closing by itself later, and is closed by the next close request.
            if self.closing_after_save.take().is_some() {
                self.close_anyway = true;
            }
            // So does File › New or File › Open, as the command itself would have.
            if let Some((id, params)) = self.after_save.take() {
                opening::forget_unopened(&id, &params);
                let error = format!("the mailbox couldn't be saved first, so it stays open ({e})");
                self.after_save_outcome = Some(json!({"command": id, "ok": false, "error": error}));
            }
        }
        // Closing waited for the state it was asked to close with: written (a download going on
        // meanwhile has changed the mailbox since, and `save_on_exit` writes that), or nothing is
        // left to write.
        if let Some(target) = self.closing_after_save
            && (self.saved_rev >= target || free)
        {
            self.closing_after_save = None;
            self.close_ready = true;
            self.quit_requested = true;
        }
        // File › New or File › Open runs once the saver is done with the file (it is handed
        // nothing newer meanwhile, below), writing what changed since itself. Run any earlier,
        // it would wait for the file and give up. Never on the way out: a window about to close
        // doesn't open another mailbox first (#134).
        if free
            && !self.close_ready
            && let Some((id, params)) = self.after_save.take()
        {
            self.running_after_save = true;
            let r = self.run(&id, params.clone());
            self.running_after_save = false;
            // (Refused, as something was typed meanwhile, say: what was read of the file goes.)
            if r.is_err() {
                opening::forget_unopened(&id, &params);
            }
            self.after_save_outcome = Some(match r {
                Ok(result) => json!({"command": id, "ok": true, "result": result}),
                Err(error) => json!({"command": id, "ok": false, "error": error}),
            });
        }
        if !self.autosave || self.session.rev() == self.saved_rev || self.after_save.is_some() {
            return;
        }
        // From the first change on, whatever replaces the mailbox (File › Open, File › New)
        // writes what is unsaved first.
        if let (Some(saver), Some(path)) = (&self.services.saver, &self.session.path) {
            saver.follow(path);
        }
        // The browser's storage won't take it (what is there couldn't be read, or another tab
        // saved there): nothing is written, and that is said once, until the owner chooses.
        if let Some(state) = opening::stored_state(self).filter(|state| *state != opening::StoredState::Kept) {
            if self.unkept_said != Some(state) {
                self.unkept_said = Some(state);
                if let Some(why) = opening::unkept_text(state) {
                    self.status(why);
                }
            }
            return;
        }
        self.unkept_said = None;
        let now = now_ms();
        if now - self.last_autosave < 3000.0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
            return;
        }
        self.last_autosave = now;
        let rev = self.session.rev();
        let result = if let Some(persist) = &self.services.persist {
            opening::write_kept(self, persist)
        } else if let (Some(saver), Some(path)) = (&self.services.saver, &self.session.path) {
            // A snapshot costs next to nothing (the items are shared), and is only taken of a
            // state not already on its way. Writing it is the saver's business, all of it on its
            // own thread however large the mailbox; `collect_saves` hears how it went. Asking
            // again until then changes nothing.
            saver.submit(path, &self.session.mailbox, rev);
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
            return;
        } else if self.session.path.is_some() {
            self.session.run("file.save", &json!({})).map(|_| ()).map_err(|e| e.to_string())
        } else {
            return;
        };
        match result {
            Ok(()) => self.saved_rev = rev,
            Err(e) => {
                log::warn!("saving the mailbox failed: {e}");
                self.status(save_failed(&e));
            }
        }
    }

    /// What the background saver got done since the last look ([`Services::saver`]). Returns
    /// why the open mailbox's last state handed in couldn't be written, if it couldn't.
    fn collect_saves(&mut self) -> Option<String> {
        let reports = self.services.saver.as_ref()?.reports();
        let mut failed = None;
        for report in reports {
            // About a mailbox that isn't the one open any more: nothing to tell the owner.
            if self.session.path.as_deref() != Some(report.path.as_path()) {
                if let Err(e) = &report.result {
                    log::warn!("saving {} failed: {e}", report.path.display());
                }
                continue;
            }
            match report.result {
                Ok(()) => {
                    self.saved_rev = self.saved_rev.max(report.rev);
                    if report.rev == self.session.rev() {
                        self.session.dirty = false;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let stays = mailcraft_engine::store::removed_mail_stays(&report.path);
                        let said = std::mem::replace(&mut self.stays_said, stays.is_some());
                        if let Some(e) = stays.filter(|_| !said) {
                            self.status(i18n::fmt(
                                tl!("Mail you removed can still be read in the mailbox file, which couldn't be written without it: {error}"),
                                &[("error", &e)],
                            ));
                        }
                    }
                }
                Err(e) => {
                    log::warn!("saving the mailbox failed: {e}");
                    self.status(save_failed(&e));
                    // Tried again in ten seconds rather than three: a full disk needs a moment.
                    self.last_autosave = now_ms() + 7000.0;
                    failed = Some(e);
                }
            }
        }
        failed
    }

    /// Whether File › New or Open would wait for the background saver to write the mailbox first
    /// ([`Self::through_saver`]), and run later.
    pub(crate) fn waits_for_save(&self) -> bool {
        let (Some(saver), Some(_)) = (&self.services.saver, &self.session.path) else { return false };
        !self.running_after_save && (self.session.rev() != self.saved_rev || saver.progress().is_some())
    }

    /// With a background saver keeping the mailbox file, what writes that file doesn't do it on
    /// the window's thread, where it would wait for whatever the saver is in the middle of (the
    /// first save after a large download) and then do the writing itself: Save hands the mailbox
    /// to the saver as the timer does, and New or Open, which write what is unsaved first, hand
    /// it over and run once it is written, the window going on meanwhile. `None`: the command
    /// runs as it is.
    fn through_saver(&mut self, id: &str, params: &Value) -> Option<Result<Value, String>> {
        let (Some(saver), Some(path)) = (&self.services.saver, &self.session.path) else { return None };
        let rev = self.session.rev();
        match id {
            // Where it is kept. (Saved to another file, which keeps it from then on, it is written
            // there and then, as before.)
            "file.save" if params.get("path").and_then(Value::as_str).is_none_or(|p| std::path::Path::new(p) == path) => {
                saver.submit(path, &self.session.mailbox, rev);
                Some(Ok(json!({"path": path.to_string_lossy(), "background": true})))
            }
            // The window closes once the save it waits for is done: closing wins, and nothing
            // else opens on the way out (#134).
            "file.new" | "file.open" if !self.running_after_save && (self.closing_after_save.is_some() || self.close_ready) => {
                Some(Err(format!("{id} wasn't run: MailCraft closes once the mailbox is saved")))
            }
            "file.new" | "file.open" if !self.running_after_save => {
                if rev != self.saved_rev {
                    saver.submit(path, &self.session.mailbox, rev);
                } else if saver.progress().is_none() {
                    return None;
                }
                // Asked again meanwhile: the newer request takes the place of the older.
                if let Some((before, waited)) = self.after_save.replace((id.to_string(), params.clone())) {
                    opening::forget_unopened(&before, &waited);
                    self.after_save_outcome = Some(json!({"command": before, "ok": false, "error": format!("{id} was asked for instead")}));
                } else {
                    self.after_save_outcome = None;
                }
                Some(Ok(json!({"pending": "save"})))
            }
            _ => None,
        }
    }

    /// A File › New or File › Open waiting for the saver gives way to closing the window: the
    /// owner asked to close after it, and the window would otherwise open the other mailbox the
    /// moment the save is done and then close on it (#134). An agent that was answered
    /// `"pending": "save"` hears that it didn't happen, and why.
    fn drop_for_close(&mut self) {
        // Nor is a mailbox read in the background opened on the way out.
        opening::cancel_ahead(self);
        if let Some((id, params)) = self.after_save.take() {
            opening::forget_unopened(&id, &params);
            self.after_save_outcome = Some(json!({"command": id, "ok": false, "error": "the window was closed instead"}));
        }
    }

    /// How saving is going, for `ui.inspect`: how far the saver has got (`null`: nothing waiting or
    /// being written), whether closing waits for it, the command that waits for it (`file.new`,
    /// `file.open`), and what became of the last one that did.
    pub fn saving_inspect(&self) -> Value {
        use mailcraft_engine::io::SaveStage;
        let progress = self.save_progress.map(|p| {
            let stage = match p.stage {
                SaveStage::Waiting => "waiting",
                SaveStage::Messages => "messages",
                SaveStage::Content => "content",
                SaveStage::Sweeping => "sweeping",
            };
            json!({"stage": stage, "done": p.done, "total": p.total, "millis": p.millis})
        });
        json!({
            "progress": progress,
            "closing": self.closing_after_save.is_some(),
            "pending": self.after_save.as_ref().map(|(id, _)| id),
            "last": self.after_save_outcome,
        })
    }

    /// What the status bar says of a save that is taking a while (the first after a large
    /// download): how far it has got. Nothing for a save of a moment, unless something waits
    /// for it (closing the window, File › Open).
    pub fn saving_text(&self) -> Option<String> {
        use mailcraft_engine::io::SaveStage;
        let p = self.save_progress?;
        let waited_for = self.closing_after_save.is_some() || self.after_save.is_some();
        // Tidying the content folder is nothing to tell, unless something waits for it.
        if !waited_for && (p.millis < SAVING_SHOWN_AFTER_MS || p.stage == SaveStage::Sweeping) {
            return None;
        }
        let (done, total) = (p.done.to_string(), p.total.to_string());
        let text = match p.stage {
            SaveStage::Messages if p.total > 0 => {
                i18n::fmt(tl!("Saving the mailbox… {done} of {total} messages"), &[("done", &done), ("total", &total)])
            }
            SaveStage::Content if p.total > 0 => {
                i18n::fmt(tl!("Saving the mailbox… writing {done} of {total} bodies and attachments"), &[("done", &done), ("total", &total)])
            }
            SaveStage::Sweeping => tl!("Tidying the mailbox's content folder…").to_string(),
            _ => tl!("Saving the mailbox…").to_string(),
        };
        Some(if self.closing_after_save.is_some() {
            i18n::fmt(tl!("{saving} · MailCraft closes when it is done"), &[("saving", &text)])
        } else if self.after_save.is_some() {
            i18n::fmt(tl!("{saving} · the other mailbox opens when it is done"), &[("saving", &text)])
        } else {
            text
        })
    }

    /// The Edit menu's input the main window takes this frame (#1500): all of it while the main
    /// window has the keyboard. While it hasn't, a window of its own that has takes it
    /// ([`windows`]); what no window took in a whole frame is dropped, so it doesn't land in a
    /// text field later, also when the main window gets the keyboard back in the meantime.
    fn edit_keys_for_main(&mut self, has_keyboard: bool) -> Vec<egui::Event> {
        if std::mem::take(&mut self.edit_keys_waited) {
            self.edit_keys.clear();
        }
        if has_keyboard {
            return std::mem::take(&mut self.edit_keys);
        }
        self.edit_keys_waited = !self.edit_keys.is_empty();
        Vec::new()
    }

    /// What a password's eye has to know of the window (#438): whether it is being captured
    /// (a screenshot is waited for, or every frame is one), and whether this frame's input came
    /// from the control channel.
    pub(crate) fn secret_watch(&self) -> secret_field::Watch {
        let captured = self.headless_shots || !self.queued_shots.is_empty() || !self.pending_shots.is_empty();
        secret_field::Watch { captured, driven: self.driven }
    }

    /// Whether an agent's picture of the window is waiting to be taken.
    pub(crate) fn agents_picture_waits(&self) -> bool {
        self.pending_shots.iter().any(|p| p.5.is_some())
    }

    /// Inject synthetic input events from the control channel (one pointer event per frame), and
    /// the Edit menu's input while the main window has the keyboard.
    pub fn raw_input_hook(&mut self, raw: &mut egui::RawInput) {
        let main_has_keyboard = raw.viewport().focused != Some(false);
        raw.events.extend(self.edit_keys_for_main(main_has_keyboard));
        let owners = owners_press(&raw.events);
        agent_gate::drop_input(self, owners);
        self.driven = !self.synthetic.is_empty();
        if self.synthetic.is_empty() {
            return;
        }
        self.touch_control();
        let n = match self.synthetic.first() {
            Some(egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }) => 1,
            _ => self.synthetic.iter().position(|e| matches!(e, egui::Event::Key { pressed: false, .. })).map_or(self.synthetic.len(), |i| i + 1),
        };
        if let Some(egui::Event::PointerMoved(p) | egui::Event::PointerButton { pos: p, .. }) = self.synthetic.first() {
            raw.events.push(egui::Event::PointerMoved(*p));
        }
        let n = n.min(self.synthetic.len());
        raw.events.extend(self.synthetic.drain(..n));
    }

    /// Have the mailbox, and the appointments that stand open, read by the clock of the zone the
    /// calendar is shown in now ([`Session::settle_zone`](mailcraft_engine::Session::settle_zone)):
    /// nothing to do but when that zone has changed. Called with every frame, and by whatever
    /// changes the zone.
    pub fn follow_zone(&mut self) {
        let was = self.session.mailbox.written_in();
        let shown = self.session.zone();
        if was == Some(shown) && self.shown_zone == Some(shown) {
            return;
        }
        // (The forms are told also when the mailbox had nothing in it for a zone to matter to.)
        let before = self.shown_zone.replace(shown).or(was);
        self.session.settle_zone();
        if let Some(before) = before.filter(|before| *before != shown && !shown.is_local()) {
            windows::rezone(self, before);
        }
    }

    /// Lay out the window.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let t0 = now_ms();
        let ctx = ui.ctx().clone();
        self.apply_language();
        // Fonts installed by `logic` take effect on the next frame.
        if self.fonts_frames < 2 {
            self.fonts_frames += 1;
            ctx.request_repaint();
            return;
        }
        // Waiting for the mailbox: the opening screen and nothing else.
        if self.opening.is_some() {
            // (Enter in the recovery key's field, #406.)
            keys::gate_main(self, &ctx);
            opening::show(self, ui);
            return;
        }
        let t = theme::Tokens::get(&ctx);
        self.hit.clear();
        // What was chosen in a text's menu, for a text of the main window, before anything reads
        // the input.
        let menus = text_menu::deliver(&ctx);
        // (Before the shortcuts take their keys.)
        self.by_hand = owner_input(&ctx);
        // The computer may have been carried to another time zone since the last frame: the
        // mailbox's times are put by the new clock before anything of it is drawn, and so are
        // the appointments that stand open.
        self.follow_zone();
        // A smartcard that wanted its PIN for a Digital signature is asked about (#30).
        self.ask_for_signing_pin();
        // Escape and Enter go to one place, and to nothing under it: worked out here, before
        // anything reads them (#406). The agent's question is on top of everything.
        keys::gate_main(self, &ctx);
        agent_gate::keys(self, &ctx);
        // What Command Search handed over for the Calendar, once the Calendar is in front again.
        calendar_view::after_search(self, &ctx);
        // Windows of their own (a message, an appointment), before the shortcuts: their keys are
        // not also the main window's where they are inside it.
        windows::show(self, &ctx);
        // The main window acts on the reading pane's message being written (#286).
        let fronted = windows::compose_window::front_pane(self);
        sync_panel::escape(self, &ctx);
        // Advanced Search closes when what it was opened for has gone, and on Escape, before the
        // window's Escape ends the search (#329).
        advanced_search::follow(self);
        advanced_search::escape(self, &ctx);
        // Shortcuts first, so the frame shows what the key did.
        keys::global_shortcuts(self, &ctx);
        agent_pages::note(self, &ctx);
        if self.ui.backstage {
            backstage::show(self, ui);
        } else {
            // The module bar stands beside the tabs and the ribbon, from under the title bar down
            // to the status bar across the window's foot: both are laid out before the ribbon.
            chrome::title_bar(self, ui);
            chrome::sync_bar_rest(self, ui.ctx());
            chrome::status_bar(self, ui);
            // The question about checking for new versions, at the first starts: above the status bar.
            updates::question(self, ui);
            settings_notice::bar(self, ui);
            kept_unsaved::bar(self, ui);
            microsoft_removed::bar(self, ui);
            opening::stored_bar(self, ui);
            software::bar(self, ui);
            unconfirmed::bar(self, ui);
            // Undo Send's wait is running: "Sending in 5 s · Undo".
            send_later::undo_bar(self, ui);
            nav::module_bar(self, ui);
            ribbon::show(self, ui);
<<<<<<< HEAD
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| match self.session.view.module {
                mailcraft_engine::Module::Mail => mail_view::show(self, ui),
                mailcraft_engine::Module::Calendar => calendar_view::show(self, ui),
                mailcraft_engine::Module::People => people_view::show(self, ui),
                mailcraft_engine::Module::Tasks => tasks_view::show(self, ui),
                mailcraft_engine::Module::Notes => notes_view::show(self, ui),
            });
=======
            // The panes keep the ribbon's gap (8) from the window's left and right edges.
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas).inner_margin(egui::Margin::symmetric(8, 0))).show(
                ui,
                |ui| match self.session.view.module {
                    mailcraft_engine::Module::Mail => mail_view::show(self, ui),
                    mailcraft_engine::Module::Calendar => calendar_view::show(self, ui),
                    mailcraft_engine::Module::People => people_view::show(self, ui),
                    mailcraft_engine::Module::Tasks => tasks_view::show(self, ui),
                },
            );
>>>>>>> upstream/main
        }
        windows::compose_window::back(self, fronted);
        sync_panel::show(self, &ctx);
        // (Unless a window of the system has drawn it over itself.)
        if !std::mem::take(&mut self.windows.dialog_shown) {
            windows::show_dialog(self, &ctx);
        }
        mailbox_encryption::show(self, &ctx);
        self.show_data_removal(&ctx);
        close_to_tray::show(&ctx, self);
        reminders::show(self, &ctx);
        // What was chosen in a text's menu, once everything that has one is drawn.
        text_menu::carry_out(self, &ctx);
        // Over everything: what an agent wants that needs the owner.
        agent_gate::show(self, &ctx);
        // (Again: what this frame drew may have been opened, or closed, by what was pressed in it.)
        agent_pages::note(self, &ctx);
        // While messages are dragged: the pointer for what is under it (#430).
        drag_pointer::apply(&ctx);
        self.by_hand = false;
        let noted = self.note_refused_documents();
        if noted.added {
            // (The status bar and the problems list were drawn before this frame found it.)
            ctx.request_repaint();
        } else if noted.busy {
            // The documents' thread doesn't wake the window: it may record a refusal after this.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        self.refusal();
        self.google_not_revoked_box();
        self.graph_switch_box(&ctx);
        let title = window_title(&self.title_stem());
        if title != self.sent_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.sent_title = title;
        }
        // Pictures are kept as textures only while something on screen shows them.
        reading::images::Pictures::of(&ctx).lock().unwrap_or_else(|e| e.into_inner()).release_unseen(&ctx);
        self.frame_ms = now_ms() - t0;
        self.report_dirty();
        text_menu::finish(&ctx, menus);
    }

    /// MailCraft's files and sign-ins are being removed on their thread ([`data_removal`]): the
    /// window neither hides nor closes until it is done.
    /// (And while the mailbox's encryption is being changed, for the same reason.)
    pub fn removing_data(&self) -> bool {
        self.data_removal.is_some() || self.mailbox_encryption.converting()
    }

    /// The window's close button. MailCraft saves by itself, so closing only waits for a message
    /// being written: `false` keeps the window open and asks about it.
    pub fn close_requested(&mut self) -> bool {
        // What closing waited for being written lets this one close request through, and no
        // later one: held below by a question, the close the owner asks for next waits again for
        // whatever the saver is at by then.
        // MailCraft's files are going: closing now would leave half of them. It quits when done.
        if self.data_removal.is_some() || self.mailbox_encryption.converting() {
            return false;
        }
        let (ready, anyway) = (std::mem::take(&mut self.close_ready), std::mem::take(&mut self.close_anyway));
        // Still opening: nothing to wait for or write.
        if self.opening.is_some() {
            return true;
        }
        self.keep_date_format();
        // Every message being written goes to Drafts, unasked (#286); one that can't be is asked
        // about, as before.
        if !windows::compose_window::save_all_for_quit(self) && dialogs::unsaved_closed_by(self, "file.new", &json!({})) > 0 {
            self.set_dialog(Some(dialogs::leaving(self, "quit", json!({}))));
            return false;
        }
        // An appointment window with unsaved changes asks about them first.
        if windows::hold_quit(self) {
            return false;
        }
        // The signature open in File › Signatures is kept, as leaving the page keeps it (#1746).
        // One that can't be is shown, saying why, and the next close leaves it as it is.
        if let Err(why) = self.keep_signature()
            && self.hold_signature(true)
        {
            // A close that waited for a save would come by itself, and be taken for the next one.
            self.closing_after_save = None;
            self.quit_requested = false;
            // Nor may an Open that waited bring another mailbox under the signature being put
            // right: Save would then change the one of that name there.
            self.drop_for_close();
            let text = crate::i18n::fmt(tl!("The signature couldn't be saved: {why}. Close again to leave it unsaved."), &[("why", &why)]);
            signatures::refuse(self, text);
            return false;
        }
        // What closing waited for is written, or couldn't be (the owner was told): it closes.
        if ready || anyway {
            self.drop_for_close();
            return true;
        }
        // What is still to be written (the first save after a large download can take minutes)
        // is written with the window still there, saying how far it has got; it closes when that
        // is done. Asked again meanwhile, it goes on waiting, saying so: closing then would leave
        // the last changes unwritten, for `save_on_exit` waits a while at most.
        if let (Some(saver), Some(path)) = (&self.services.saver, &self.session.path) {
            if self.closing_after_save.is_some() {
                self.quit_requested = false;
                return false;
            }
            let rev = self.session.rev();
            let unsaved = self.autosave && rev != self.saved_rev;
            if unsaved {
                saver.submit(path, &self.session.mailbox, rev);
            }
            // (A sweep of the content folder writes nothing of the mailbox: it isn't waited for,
            // #586, and is left where it got to.)
            let writing = saver.progress().is_some_and(|p| p.stage != mailcraft_engine::io::SaveStage::Sweeping);
            if unsaved || writing {
                self.closing_after_save = Some(rev);
                self.quit_requested = false;
                // Closing waits for the save now: an Open that waited for it too gives way.
                self.drop_for_close();
                return false;
            }
        }
        self.drop_for_close();
        true
    }

    /// The window is going away: write the changes the timer hadn't got to yet, and wait for
    /// whatever is still being written, for a while at most (the window waited for the long save
    /// already, [`MailApp::close_requested`]: what is left is what changed since, a short one).
    /// `Err` says why the mailbox couldn't be saved.
    pub fn save_on_exit(&mut self) -> Result<(), String> {
        self.answer_before_leaving();
        let result = self.save_where_it_is();
        #[cfg(not(target_arch = "wasm32"))]
        if let (Err(why), Some(path)) = (&result, self.session.path.clone())
            && mailcraft_engine::store::out_of_sight(&path).is_some()
        {
            // Nothing is written where the mailbox's name leads now, or its folder is gone, and nothing of it is lost: all of it goes
            // into a new file, which the next start tells of.
            let own = self.services.data_folder.as_ref().map(|folder| folder.path.clone());
            let (path, missing, waiting) =
                mailcraft_engine::cmd::file::keep_unsaved(&mut self.session, own.as_deref()).map_err(|e| format!("{why}; nor in a new file: {e}"))?;
            self.saved_rev = self.session.rev();
            log::warn!("{why} (at the end it was kept as {})", path.display());
            kept_unsaved::add(self, kept_unsaved::KeptUnsaved { path: path.to_string_lossy().into_owned(), missing, waiting });
            return Ok(());
        }
        result
    }

    fn save_where_it_is(&mut self) -> Result<(), String> {
        // Its data was removed from this computer: writing now would bring some of it back.
        // And a window that was still opening its mailbox has nothing to write.
        if self.data_removed || self.opening.is_some() {
            return Ok(());
        }
        // What a run under way did on the server so far goes into what is saved.
        self.end_runs_to_leave();
        let unsaved = self.autosave && self.session.path.is_some() && (self.session.dirty || self.session.rev() != self.saved_rev);
        if let (Some(saver), Some(path)) = (&self.services.saver, &self.session.path) {
            // Through the saver too, never in place: a save in place would wait out whatever the
            // saver is in the middle of, for as long as that takes. The newest state goes in, an
            // older one still waiting gives way to it, and the wait for both is bounded.
            let rev = self.session.rev();
            if unsaved {
                saver.submit(path, &self.session.mailbox, rev);
            }
            saver.flush();
            let mut failed = self.collect_saves();
            // (Nothing comes after this to try it again. One that failed because somebody else wrote
            // the file meanwhile keeps theirs aside now, and is written.)
            if unsaved
                && failed.is_some()
                && let (Some(saver), Some(path)) = (&self.services.saver, &self.session.path)
            {
                saver.submit(path, &self.session.mailbox, rev);
                saver.flush();
                failed = self.collect_saves();
            }
            if unsaved && self.saved_rev < rev {
                return Err(failed
                    .unwrap_or_else(|| "it was still being written when MailCraft stopped waiting; the file is as the last save left it".into()));
            }
            return Ok(());
        }
        let mut result = Ok(());
        if unsaved {
            // In place: this is the newest state, and an older one still waiting gives way to it.
            result = self.session.run("file.save", &json!({})).map(|_| ()).map_err(|e| e.to_string());
            if result.is_ok() {
                self.saved_rev = self.session.rev();
            }
        }
        result
    }

    fn drain_control(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.control_rx.take() else { return };
        while let Ok(req) = rx.try_recv() {
            // Its caller stopped waiting, and was told that it wasn't carried out.
            if !req.ticket().take() {
                log::info!("control: a request whose caller stopped waiting is left alone");
                continue;
            }
            let reply = req.reply.clone();
            let before = self.session.last_begun();
            match control::handle(self, ctx, &req) {
                control::Outcome::Done(v) => {
                    self.note_written(&req, before, &v);
                    let _ = reply.send(v);
                }
                control::Outcome::Screenshot { path, inline } => {
                    // (Each waiting one costs a connection's thread: past the cap it is refused.)
                    // (An agent's are counted by themselves, so that they never crowd the owner's out.)
                    let from_agent = req.agent.is_some();
                    if self.pending_shots.iter().filter(|p| p.5.is_some() == from_agent).count() >= MAX_SHOTS {
                        let _ = reply.send(json!({"ok": false, "error": "too many screenshots are waiting: ask again in a moment"}));
                        continue;
                    }
                    self.shot_token += 1;
                    let token = self.shot_token;
                    let agent = req.agent.is_some().then_some(self.epoch);
                    self.queued_shots.push((token, now_ms() + 120.0, 0));
                    self.pending_shots.push((token, path, inline, reply, now_ms() + 8000.0, agent));
                }
                // The owner is asked first; the answer goes back from there.
                control::Outcome::Pending => {}
            }
        }
        self.control_rx = Some(rx);
    }

    fn issue_screenshots(&mut self, ctx: &egui::Context) {
        let now = now_ms();
        let sink = self.shot_images.clone();
        let (drawn, unlisted) = (self.decrypted_drawn, self.unlisted_drawn);
        let agents: Vec<(u64, u64)> = self.pending_shots.iter().filter_map(|p| p.5.map(|asked| (p.0, asked))).collect();
        let mut refused = Vec::new();
        self.queued_shots.retain_mut(|(token, at, frames)| {
            *frames += 1;
            if now >= *at && *frames >= 3 {
                let token = *token;
                // An agent's picture is not taken of a frame that showed what an Encrypted message
                // opened to, or a page it is given no picture of, however that came to be on
                // screen after it was asked for.
                if agents.iter().any(|(t, asked)| *t == token && drawn.max(unlisted).is_some_and(|d| d >= *asked)) {
                    refused.push(token);
                    return false;
                }
                let sink = sink.clone();
                let repaint = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                    sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((token, image));
                    repaint.request_repaint();
                })));
                false
            } else {
                true
            }
        });
        for token in refused {
            self.refuse_shot(token);
        }
        if !self.queued_shots.is_empty() || !self.pending_shots.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    /// An agent's screenshot is answered with a refusal: what an Encrypted message opened to was on
    /// screen, in the reading pane, a row of the list or a reply's line; or a page that isn't one
    /// of those it is given a picture of ([`agent_pages`]).
    fn refuse_shot(&mut self, token: u64) {
        if let Some(i) = self.pending_shots.iter().position(|(t, ..)| *t == token) {
            let (_, _, _, reply, _, asked) = self.pending_shots.remove(i);
            if !asked.is_some_and(|asked| self.decrypted_drawn.is_some_and(|d| d >= asked)) {
                let _ = reply.send(json!({"ok": false, "error": agent_pages::NO_PICTURE}));
                return;
            }
            let _ = reply.send(json!({"ok": false, "error": "something an Encrypted message opened to was in the window while the screenshot was waiting: that isn't shown to agents, so there is no screenshot"}));
        }
    }

    fn collect_screenshots(&mut self) {
        if self.pending_shots.is_empty() {
            return;
        }
        let events: Vec<_> = std::mem::take(&mut *self.shot_images.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
        for (token, image) in events {
            // (The picture was taken after the frame; what was drawn since it was asked for counts.)
            let asked = self.pending_shots.iter().find(|p| p.0 == token).and_then(|p| p.5);
            if asked.is_some_and(|asked| self.decrypted_drawn.max(self.unlisted_drawn).is_some_and(|d| d >= asked)) {
                self.refuse_shot(token);
                continue;
            }
            if let Some(i) = self.pending_shots.iter().position(|(t, ..)| *t == token) {
                let (_, path, inline, reply, ..) = self.pending_shots.remove(i);
                let _ = reply.send(if inline { control::inline_screenshot(&image) } else { control::save_screenshot(&image, path.as_deref()) });
            }
        }
        let now = now_ms();
        self.pending_shots.retain(|(_, _, _, reply, deadline, _)| {
            if now < *deadline {
                return true;
            }
            let _ = reply.send(json!({"ok": false, "error": "no frame was presented (window hidden?)"}));
            false
        });
    }
}

/// A list's saved choice of account, when `address` says it is the same account in `mailbox`;
/// else All accounts (a file from before the address was kept says nothing, so All too).
fn restored_choice(mailbox: &mailcraft_model::Mailbox, choice: mailcraft_model::AccountChoice, address: &str) -> mailcraft_model::AccountChoice {
    let address = address.trim();
    match choice {
        mailcraft_model::AccountChoice::Account(id)
            if address.is_empty() || !mailbox.account(id).is_some_and(|a| a.email.trim().eq_ignore_ascii_case(address)) =>
        {
            mailcraft_model::AccountChoice::All
        }
        choice => choice,
    }
}

/// What the owner is told when part of the mailbox file was damaged and left out as it opened.
pub fn damaged_mailbox_notice() -> String {
    tl!("Part of the mailbox file is damaged and was left out, so some recent changes may be missing. The file as it was is kept beside it the next time the mailbox is saved.").to_string()
}

/// What the owner is told of the messages a mailbox just opened marked to be fetched again
/// (`mailcraft_engine::cmd::file::after_opening`): those kept with characters that couldn't be
/// read (#185, #650), and those an earlier version put back empty after a refused delete for
/// good (#793). Nothing for none.
pub fn fetched_again_notices(unreadable: usize, hollow: usize) -> Vec<String> {
    let mut out = Vec::new();
    if unreadable > 0 {
        out.push(
            tln!(
                unreadable,
                "{n} message with characters that couldn't be read is being downloaded again.",
                "{n} messages with characters that couldn't be read are being downloaded again."
            )
            .to_string(),
        );
    }
    if hollow > 0 {
        out.push(
            tln!(
                hollow,
                "{n} message that came back empty after a refused delete is being downloaded again.",
                "{n} messages that came back empty after a refused delete are being downloaded again."
            )
            .to_string(),
        );
    }
    out
}

/// What the status bar says after a command the user ran, when it is worth saying.
/// The window's input this frame came from the owner's hand: a press or a release of the pointer,
/// or a key going down (#152). Moving the pointer about isn't doing anything.
fn owner_input(ctx: &egui::Context) -> bool {
    ctx.input(|i| owners_press(&i.events))
}

fn owners_press(events: &[egui::Event]) -> bool {
    events.iter().any(|e| matches!(e, egui::Event::PointerButton { .. } | egui::Event::Key { pressed: true, .. }))
}

/// Whether a command's refusal of what the owner just did is said in a message box (#152). The
/// window's own commands (`ui.*`) say what they need where they are; and a command that wasn't
/// available (`not available: …`), was given what it can't take, or had nothing to do is no
/// refusal: those stay in the status bar.
/// A problem of a Send/Receive as it is shown: in the interface's language, where it is
/// MailCraft's own words, and not too long.
fn problem_line(said: &mailcraft_i18n::Text) -> String {
    said.in_lang(i18n::current()).chars().take(MAX_PROBLEM).collect()
}

/// A problem not too long to keep: each value said as it is (a server's reason, a folder's name)
/// is cut to what is ever shown, and the line is still said in the interface's language
/// ([`problem_line`] cuts the whole of it).
fn bounded_problem(said: mailcraft_i18n::Text) -> mailcraft_i18n::Text {
    said.map_plain(&|value: String| if value.chars().count() > MAX_PROBLEM { value.chars().take(MAX_PROBLEM).collect() } else { value })
}

/// The "account" of the Send/Receive problems that are not an account's: documents kept beside
/// the mailbox that the computer refused to remove (#2816). No account has the id 0.
const REFUSED_DOCUMENTS: Id = 0;

/// The most folders of refused documents the window names; the rest are counted.
const MAX_REFUSED_SHOWN: usize = 32;

/// The most folders past those it tells apart, so that one refused again is not counted twice.
const MAX_REFUSED_COUNTED: usize = 4096;

/// What the owner was told would let go of the changes in the open signature: closing the window or
/// leaving its page, and all that Save would have kept of it then ([`MailApp::signature_held`]).
#[derive(PartialEq, Eq)]
pub(crate) struct SignatureHeld {
    closing: bool,
    signature: mailcraft_model::signature::Signature,
    text: mailcraft_model::rich::RichText,
}

/// What the status bar says of a save that failed.
fn save_failed(error: &str) -> String {
    i18n::fmt(tl!("Couldn't save the mailbox: {error}"), &[("error", &mailcraft_engine::io::save_error(error, i18n::current()))])
}

/// What the window has said of documents that were refused (#2816) for the mailbox now open.
#[derive(Default)]
pub(crate) struct RefusedReport {
    /// The folders named, each with what was said of it.
    named: Vec<(std::path::PathBuf, String)>,
    more: std::collections::HashSet<std::path::PathBuf>,
}

/// What [`MailApp::note_refused_documents`] found: whether the documents' thread was still busy,
/// and whether anything was added to what the window says.
pub(crate) struct Noted {
    pub(crate) busy: bool,
    pub(crate) added: bool,
}

/// The most characters of a Send/Receive problem that are kept and shown.
const MAX_PROBLEM: usize = 600;

/// The title of a window that shows `name`.
pub(crate) fn window_title(name: &str) -> String {
    i18n::fmt(tl!("{name} - MailCraft"), &[("name", name)])
}

/// Why a dialog doesn't come up in the place of the one that is open ([`MailApp::set_dialog`]).
const DIALOG_OPEN: &str = tl_later!("Close the dialog that is open first");

pub(crate) fn refusal_worth_a_box(id: &str, error: &str) -> bool {
    let quiet = ["not available:", "unknown command", "bad parameters:", "nothing "];
    let lower = error.trim_start().to_lowercase();
    (!id.starts_with("ui.") || [attachment_open::OPEN_DRAFT, attachment_open::OPEN_PICTURE].contains(&id))
        && !error.trim().is_empty()
        && !quiet.iter().any(|q| lower.starts_with(q))
}

fn feedback(id: &str, v: &Value) -> Option<String> {
    let n = |k: &str| v.get(k).and_then(Value::as_u64);
    match id {
        // Waiting for a time (Delay Delivery, Send Later): in the Outbox until then (#950). The wait of Undo Send has its own line.
        "compose.send" | "compose.sendLater"
            if v.get("queued").and_then(Value::as_bool) == Some(true)
                && v.get("sendAt").is_some_and(|at| !at.is_null())
                && v.get("wait").and_then(Value::as_bool) != Some(true) =>
        {
            Some(tl!("In the Outbox: it waits for its time").to_string())
        }
        // What a server refused for good of changes to contacts, said once (#1917).
        // Each one names its contact, as the engine says it; the first three, and how many more.
        "sync.applyContactChanges" => {
            let said: Vec<&str> = v.get("messages").and_then(Value::as_array)?.iter().filter_map(Value::as_str).collect();
            let mut line = said.iter().take(3).copied().collect::<Vec<_>>().join(" ");
            // (The engine keeps a few lines; `refused` counts every refusal.)
            let refused = v.get("refused").and_then(Value::as_u64).map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
            let more = said.len().max(refused).saturating_sub(said.len().min(3));
            if more > 0 {
                line = format!("{line} {}", tln!(more as u64, "And {n} more change was put back.", "And {n} more changes were put back."));
            }
            (!line.is_empty()).then_some(line)
        }
        // Collapse All Groups that couldn't keep every group collapsed (#929): how many stayed open.
        "view.collapseAllGroups" => n("left")
            .filter(|c| *c > 0)
            .map(|c| tln!(c, "{n} group stayed open: it can't be kept collapsed", "{n} groups stayed open: they can't be kept collapsed")),
        "calendar.selectAll" => {
            let selected = tln!(n("selected")?, "{n} calendar item selected", "{n} calendar items selected");
            Some(if v.get("capped").and_then(Value::as_bool) == Some(true) {
                format!("{selected}. {}", tl!("More calendar items remain in this view"))
            } else {
                selected
            })
        }
        "compose.send" if v.get("queued").and_then(Value::as_bool) == Some(true) => Some(tl!("In the Outbox: it is on its way").to_string()),
        // Mail put into a Microsoft account from elsewhere: Microsoft's server makes it without
        // most of the original's headers, which is said rather than hidden (#451).
        "mail.move" => n("intoMicrosoft").filter(|c| *c > 0).map(|c| {
            tln!(
                c,
                "{n} message moved into the account: Send/Receive puts it on Microsoft's server, without most of its headers (such as Received)",
                "{n} messages moved into the account: Send/Receive puts them on Microsoft's server, without most of their headers (such as Received)"
            )
        }),
        "mail.copy" => n("intoMicrosoft").filter(|c| *c > 0).map(|c| {
            tln!(
                c,
                "{n} message copied into the account: Send/Receive puts it on Microsoft's server, without most of its headers (such as Received)",
                "{n} messages copied into the account: Send/Receive puts them on Microsoft's server, without most of their headers (such as Received)"
            )
        }),
        // A mailbox whose content folder lost something still opens; say how much is missing. A
        // mailbox file damaged part of the way opens as far as it can be read: that is said first.
        "file.open" => {
            let damaged = ["lostSaves", "unfinished", "lostRecords"].into_iter().any(|k| n(k).is_some_and(|c| c > 0));
            let lost = if damaged {
                Some(damaged_mailbox_notice())
            } else {
                n("unavailable").filter(|c| *c > 0).map(|c| {
                    tln!(
                        c,
                        "{n} part of a message couldn't be read from the mailbox's content folder",
                        "{n} parts of messages couldn't be read from the mailbox's content folder"
                    )
                })
            };
            // A mailbox whose Favorites were read another way than Microsoft Graph: said once.
            let graph = n("favoritesNowGraph").filter(|c| *c > 0).map(|_| tl!(favorites_sync::FAVORITES_NOW_GRAPH).to_string());
            match (lost, graph) {
                (Some(lost), Some(graph)) => Some(format!("{}. {graph}", lost.trim_end_matches('.'))),
                (lost, graph) => lost.or(graph),
            }
        }
        // A copy of the mailbox without what couldn't be read of it never passes for a whole one.
        "file.saveAs" => files::copy_not_whole(v),
        "compose.send" => Some(tl!("Sent").to_string()),
        // A clear copy of the draft left on its server is what there is to say.
        "compose.saveDraft" if v.get("clearCopyLeft").and_then(Value::as_bool) == Some(true) => Some(encryption::copy_left_note().to_string()),
        "compose.saveDraft" => Some(tl!("Draft saved").to_string()),
        "mail.markAllRead" | "rules.run" => n("changed").or(n("matched")).map(|c| tln!(c, "{n} message changed", "{n} messages changed")),
        // (A batch handed over by the import's window, `staged`, says nothing: the window does.)
        "file.importPst" if v.get("staged").is_none() => {
            let what = tln!(n("added")?, "{n} message", "{n} messages");
            Some(if v.get("dryRun").and_then(Value::as_bool) == Some(true) {
                i18n::fmt(tl!("The .pst file has {what} to import; nothing was imported"), &[("what", &what)])
            } else {
                i18n::fmt(tl!("Imported {what} from the .pst file"), &[("what", &what)])
            })
        }
        "file.importFolderTree" => {
            let messages = n("messages")?;
            let what = tln!(messages, "{n} message", "{n} messages");
            let left = n("skippedCount").unwrap_or(0);
            let name = v.get("name").and_then(Value::as_str).unwrap_or_default();
            let said = i18n::fmt(tl!("Imported {what} into the new folder {name}"), &[("what", &what), ("name", name)]);
            let stopped = v.get("stopped").and_then(Value::as_bool) == Some(true);
            // What was there already (#1401).
            let said = match n("duplicates").filter(|c| *c > 0) {
                Some(c) => i18n::fmt(
                    tl!("{said}; {already}"),
                    &[("said", &said), ("already", &tln!(c, "{n} message was already here", "{n} messages were already here"))],
                ),
                None => said,
            };
            // Mail left out is said as such (the window's dialog says which, and why); files that
            // are no mail are only counted.
            let left = match (stopped, left) {
                (true, _) => Some(tl!("not everything came in").to_string()),
                (false, 0) => None,
                (false, left) => Some(tln!(left, "{n} file left out", "{n} files left out")),
            };
            let said = match left {
                Some(left) => i18n::fmt(tl!("{said}; {left}"), &[("said", &said), ("left", &left)]),
                None => said,
            };
            Some(match files::unchecked(v) {
                Some(unchecked) => format!("{said}. {unchecked}"),
                None => said,
            })
        }
        // What didn't come in is said whatever else is (#3366).
        "file.import" => match (imported(v), files::left_out(v)) {
            (Some(said), Some(left)) => Some(format!("{said}. {left}")),
            (said, left) => said.or(left),
        },
        "people.fromMessage" if v.get("existing").and_then(Value::as_bool) == Some(true) => Some(tl!("Already in your contacts").to_string()),
        "folder.empty" => Some(match (n("removed")?, n("folders").unwrap_or(0)) {
            // (To Deleted Items, #3363.)
            (c, _) if v.get("permanently").and_then(Value::as_bool) == Some(false) => tln!(c, "{n} message moved", "{n} messages moved"),
            // (Only folders with nothing in them went, #3342.)
            (0, f) if f > 0 => tln!(f, "{n} folder removed", "{n} folders removed"),
            (c, 0) => tln!(c, "{n} message removed", "{n} messages removed"),
            (c, f) => format!("{}, {}", tln!(c, "{n} message removed", "{n} messages removed"), tln!(f, "{n} folder removed", "{n} folders removed")),
        }),
        // Copies only this computer had of mail its server has (#1401).
        "mail.removeImportedDuplicates" => Some({
            let said = match (n("removed").unwrap_or(0), v.get("preview").and_then(Value::as_bool) == Some(true)) {
                (0, _) => tl!("No copies on this computer of mail its server has were found").to_string(),
                (c, true) => tln!(
                    c,
                    "{n} copy on this computer of mail its server has would be removed",
                    "{n} copies on this computer of mail its server has would be removed"
                ),
                (c, false) => {
                    tln!(c, "{n} copy on this computer of mail its server has removed", "{n} copies on this computer of mail its server has removed")
                }
            };
            match n("kept").filter(|c| *c > 0) {
                Some(c) => format!("{said}; {}", tln!(c, "{n} kept because it differs", "{n} kept because they differ")),
                None => said,
            }
        }),
        // An appointment that goes into another calendar of its account is made there first, and
        // taken out of the one it was in once that is done: said, as it takes a moment.
        "calendar.edit" if v.get("moved").and_then(Value::as_bool) == Some(true) => {
            Some(tl!("Moving it to the other calendar: the account's server makes it there, then takes it out of this one").to_string())
        }
        "calendar.respond" => dav_answers::answered(v),
        // What went into the account's calendar, what was there already, and what stayed.
        "calendar.moveToAccount" => {
            let mut parts =
                vec![tln!(n("moved").unwrap_or(0), "{n} item moved to your account's calendar", "{n} items moved to your account's calendar")];
            if let Some(c) = n("already").filter(|c| *c > 0) {
                parts.push(tln!(c, "{n} was there already", "{n} were there already"));
            }
            let kept = v.get("kept").and_then(Value::as_array).map_or(0, Vec::len);
            if kept > 0 {
                parts.push(tln!(kept, "{n} stays on this computer", "{n} stay on this computer"));
            }
            Some(parts.join("; "))
        }
        _ => None,
    }
}

/// What an import (`file.import`'s answer `v`) brought in, and where; `None` when it was nothing.
fn imported(v: &Value) -> Option<String> {
    let n = |k: &str| v.get(k).and_then(Value::as_u64);
    let mut parts = Vec::new();
    let counts: [(&str, fn(u64) -> String); 4] = [
        ("messages", |c| tln!(c, "{n} message", "{n} messages")),
        ("events", |c| tln!(c, "{n} event", "{n} events")),
        ("tasks", |c| tln!(c, "{n} task", "{n} tasks")),
        ("contacts", |c| tln!(c, "{n} contact", "{n} contacts")),
    ];
    for (key, said) in counts {
        if let Some(c) = n(key).filter(|c| *c > 0) {
            parts.push(said(c));
        }
    }
    // What the folder held already was left out (#1401): said, and alone when nothing
    // else came in.
    let already = n("already").filter(|c| *c > 0).map(|c| tln!(c, "{n} message was already here", "{n} messages were already here"));
    if parts.is_empty() {
        return already.map(|already| i18n::fmt(tl!("Nothing new imported: {already}"), &[("already", &already)]));
    }
    let what = match &already {
        Some(already) => i18n::fmt(tl!("{what} ({already})"), &[("what", &parts.join(", ")), ("already", already)]),
        None => parts.join(", "),
    };
    // Mail meant for an account a server keeps went to a local folder (R3 spec S30,
    // #1401); moved into a Microsoft or an IMAP account from there, it is put on the
    // server (#451). Drafts stay in their own mailbox, this computer's.
    let local = v.get("local").and_then(Value::as_bool) == Some(true);
    if local && v.get("drafts").and_then(Value::as_bool) == Some(true) {
        return Some(i18n::fmt(
            tl!("Imported {what} into Drafts on this computer: a draft stays on this computer until it is sent"),
            &[("what", &what)],
        ));
    }
    if local {
        return Some(match v.get("account").and_then(Value::as_str) {
            Some("microsoft") | None => {
                i18n::fmt(tl!("Imported {what} into a local folder: move it into the account to put it on Microsoft's server"), &[("what", &what)])
            }
            Some("imap") => {
                i18n::fmt(tl!("Imported {what} into the local folder Imported: move it into the account to put it on its server"), &[("what", &what)])
            }
            Some(_) => i18n::fmt(tl!("Imported {what} into the local folder Imported, on this computer"), &[("what", &what)]),
        });
    }
    // (And which of the events aren't on all their days, in the engine's words.)
    let messages: Vec<&str> = v.get("messages").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let imported = i18n::fmt(tl!("Imported {what}"), &[("what", &what)]);
    Some(if messages.is_empty() { imported } else { format!("{imported}. {}", messages.join(" ")) })
}

/// Wall-clock milliseconds since the Unix epoch: the system clock, or the browser's on the web.
pub fn now_ms() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
    }
    // The std clock panics on wasm32-unknown-unknown, so ask the browser's.
    #[cfg(target_arch = "wasm32")]
    {
        let ms = js_sys::Date::now();
        if ms.is_finite() && ms > 0.0 { ms } else { 0.0 }
    }
}

#[cfg(test)]
mod catalogue_gaps_tests;
#[cfg(test)]
mod privacy_tests;
#[cfg(test)]
mod problem_log_tests;
#[cfg(test)]
mod product_names_tests;
#[cfg(test)]
mod shift_delete_tests;
#[cfg(test)]
mod tests;

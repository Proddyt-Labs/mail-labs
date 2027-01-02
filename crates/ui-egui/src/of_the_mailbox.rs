// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the window holds that belongs to the open mailbox or to one of its accounts, and lets go of
//! when another mailbox takes its place, or when an account signs in otherwise or goes.
//!
//! Accounts, folders and items are named by ids that are counted in each mailbox, so the same
//! number names something else in another one. **No password, sign-in, open dialog, late answer or run
//! that waits of one mailbox, or of one sign-in, is ever used for another that took its place.** What
//! names no account (a Send/Receive of them all) is the mailbox's, and goes with it. An account is
//! compared before and after every command ([`MailApp::after_accounts_changed`]).
//!
//! Both lists here are exhaustive: a new field of [`MailApp`] doesn't build until
//! [`MailApp::forget_kept`] says what becomes of it, and a new [`Dialog`] or [`Form`] until
//! [`of_the_mailbox`] does. Put a field that holds a secret, or an account's or an item's id, among
//! those that are forgotten.

use std::collections::HashSet;

use mailcraft_model::{Account, Id};

use crate::MailApp;
use crate::dialogs::Dialog;
use crate::forms::Form;

/// Whether `dialog` is about the open mailbox (an account, a folder, an item or the message being
/// written in it, or something typed for it): it closes when another mailbox takes the place of
/// that one.
pub(crate) fn of_the_mailbox(dialog: &Dialog) -> bool {
    match dialog {
        Dialog::Print(_)
        | Dialog::Folder { .. }
        | Dialog::SearchFavorite { .. }
        | Dialog::MoveItems(_)
        | Dialog::AddReminder(_)
        | Dialog::SendLater(_)
        | Dialog::Snooze(_)
        | Dialog::DavPassword(_)
        | Dialog::DavSettings(_)
        | Dialog::ReplyTo { .. }
        | Dialog::SharedMailbox { .. }
        | Dialog::OpenCalendar { .. }
        | Dialog::Subscribe { .. }
        | Dialog::Link { .. }
        | Dialog::DateTime { .. }
        | Dialog::WordCount { .. }
        | Dialog::Password { .. }
        | Dialog::DiscardDraft { .. }
        | Dialog::Confirm { .. }
        | Dialog::GraphSwitch { .. }
        | Dialog::Meeting(_)
        | Dialog::FolderProperties(_)
        | Dialog::AutomaticReplies(_)
        | Dialog::MergeContacts(_)
        | Dialog::Senders(_)
        | Dialog::DigitalSignatures(_)
        | Dialog::SigningPin(_)
        | Dialog::EncryptStop(_)
        | Dialog::MoveContacts(_)
        | Dialog::Pick(_)
        | Dialog::NameChoice(_)
        | Dialog::ViewSource(_)
        | Dialog::FindReplace(_)
        | Dialog::Spelling(_)
        | Dialog::Symbol(_) => true,
        Dialog::Form(form) => match form {
            Form::Event(_) | Form::Contact(_) | Form::Task(_) | Form::Categories(_) | Form::Rules(_) | Form::Junk(_) => true,
            // (Closed before this is asked, stopping what they asked of the host:
            // `clear_jobs_on_replace`.)
            Form::Account(_) | Form::GnomeAccounts(_) => true,
        },
        // They know the mailbox they were opened on, and say that the import stopped.
        Dialog::ImportTree(_) | Dialog::ImportPst(_) => false,
        #[cfg(not(target_arch = "wasm32"))]
        Dialog::ImportMbox(_) => false,
        // The program's own, or words to read: they name nothing of a mailbox that they act on.
        // (The owner's own keys are this computer's.)
        Dialog::Commands { .. }
        | Dialog::GoToDate { .. }
        | Dialog::Report { .. }
        | Dialog::Refused { .. }
        | Dialog::About(_)
        | Dialog::ReportProblem(_)
        | Dialog::Security(_) => false,
    }
}

/// Whose things [`MailApp::forget_kept`] lets go of.
enum Whose<'a> {
    /// The open mailbox's, whole.
    Mailbox,
    /// Those of every account but the ones here, and the one being set up (0).
    AllBut(&'a HashSet<Id>),
    /// Those of the sign-in these accounts had: they stay, and sign in otherwise.
    SignIns(&'a HashSet<Id>),
}

/// What becomes of something kept for an account when the account signs in otherwise.
enum Changed {
    Forgotten,
    Kept,
}

/// Said when a typed password isn't sent: the account is not the one it was asked for.
pub(crate) fn changed_since() -> String {
    tl!("The account's settings changed since its password was asked for: nothing was sent. Press Send/Receive to be asked again.").to_string()
}

impl MailApp {
    /// Another mailbox took the place of the open one: the dialog that is about the old one closes.
    /// (After `clear_jobs_on_replace`, which closes the ones with a host's work under way.)
    pub(crate) fn close_dialog_of_the_mailbox(&mut self) {
        // (And whatever waits behind a form.)
        self.dialog_next = None;
        if self.dialog.as_ref().is_some_and(of_the_mailbox) {
            self.set_dialog(None);
        }
    }

    /// Whether `account` still signs in as, and where, `asked_for` did, for which its password was
    /// asked: only then is what was typed sent ([`Dialog::Password`]).
    pub(crate) fn still_asked_for(&self, account: Id, asked_for: Option<&Account>) -> bool {
        let Some((before, now)) = asked_for.zip(self.session.mailbox.account(account)) else { return false };
        Self::same_sign_in_identity(before, now) && Self::secret_key("smtp", before) == Self::secret_key("smtp", now)
    }

    /// A command went through, and the accounts were `before` it as they are given: what was kept
    /// for one that is another sign-in now, or gone, is let go of. Each is compared with what it is
    /// now, so that it doesn't matter which command changed it, nor how its params named it. What the
    /// owner was told of a removed one's sign-in that may have stayed in the credential store.
    pub(crate) fn after_accounts_changed(&mut self, command: &str, before: &[Account]) -> Option<String> {
        let undone = matches!(command, "edit.undo" | "edit.redo");
        let mut said = None;
        if command == "account.remove" {
            let here = |id: &Id| self.session.mailbox.account(*id).is_some();
            // (The shared mailboxes and the archive that go with their owner sign in as it does.)
            let with_owner = |a: &Account| a.shared_of.or(a.archive_of).is_some_and(|owner| !here(&owner));
            let removed: Vec<&Account> = before.iter().filter(|a| !here(&a.id) && !with_owner(a)).collect();
            for gone in removed {
                said = self.forget_removed(gone).or(said);
            }
        }
        // What was kept for an account goes with it, however it went (the shared mailboxes of one
        // that was removed, an undo).
        self.forget_gone_sign_ins();
        for was in before {
            match self.session.mailbox.account(was.id).cloned() {
                Some(now) if now != *was => self.forget_what_changed(was, &now, undone),
                None if undone => {
                    self.forget_account_secrets(was);
                    self.drop_changed_dav_secrets(was);
                    self.forget_changed_sign_in(was);
                }
                _ => {}
            }
        }
        said
    }

    /// `gone` was removed: what it signed in with is given back where that can be, and forgotten, in
    /// memory and in the credential store. What the owner was told of what may have stayed there.
    fn forget_removed(&mut self, gone: &Account) -> Option<String> {
        let account = gone.id;
        // The Google grants it holds in memory are taken before anything is forgotten (#2196).
        let (held, access_alone) = self.google_grants_held(gone);
        // A Microsoft sign-in can't be ended from here: the owner is offered Microsoft's page
        // (decided while the tokens, which name the directory, are still known; #2633).
        self.note_microsoft_removed(gone);
        self.signed_in_grant.remove(&account);
        // A late OAuth response must never restore tokens for a removed account.
        self.cancel_pending_sign_in(account);
        // What the window keeps for it (the command took what came from its server).
        self.forget_favorites(account);
        self.dav_passwords.retain(|(id, _), _| *id != account);
        // An own identity provider is given its refresh token back, when it says where
        // (RFC 7009): on a thread of the host's, best effort; it is forgotten here either way.
        self.revoke_own_sign_in(gone);
        // Then the one the credential store holds, read just before it is deleted; all are
        // sent to be revoked, and the removal goes on whatever comes of that (#2196).
        let (stored, unattributed) = self.google_grants_stored(gone, &held);
        // (An access token alone proves nothing when Google answers it is gone: the owner is
        // told to check, unless the store gave a refresh token to send with it.)
        let unsure = unattributed || (access_alone && stored.is_empty());
        self.revoke_google_grants(held.into_iter().chain(stored).collect(), unsure);
        let shown = self.status_msg.take();
        self.forget_account_secrets(gone);
        let said = self.status_msg.as_ref().map(|(said, _)| said.clone());
        self.status_msg = self.status_msg.take().or(shown);
        said
    }

    /// The account `was` is `now` this: what was kept for the servers, the user or the provider it no
    /// longer has is not given to the new ones, nor left in the credential store, and the owner is
    /// asked again. What the change doesn't touch stays. `undone`: by Undo or Redo.
    fn forget_what_changed(&mut self, was: &Account, now: &Account, undone: bool) {
        use mailcraft_host::secrets::{OAUTH_CLIENT, user_of};
        let renamed = |kind: &str| Self::secret_key(kind, was) != Self::secret_key(kind, now);
        // A calendar and contacts server changed or gone (#209).
        self.drop_changed_dav_secrets(was);
        // End a request as soon as its credential identity changes, using the same check as
        // poll_sign_in even when the storage key remains the same.
        let same = Self::same_sign_in_identity(was, now);
        if !same {
            self.cancel_pending_sign_in(was.id);
        }
        // (Another client id or directory leaves a Microsoft account's names as they are.)
        let oauth = |a: &Account| a.oauth.as_ref().map(|o| (o.provider, o.client_id.clone(), o.tenant.clone()));
        let another = was.kind != now.kind || oauth(was) != oauth(now) || user_of(was) != user_of(now);
        let changed = another || renamed("password") || renamed("refresh");
        if changed || undone && !same {
            self.forget_changed_sign_in(was);
            if changed {
                let mut kinds = vec!["password", "refresh"];
                // (The outgoing server's has the incoming one in its name: it goes from the store
                // with that, and stays in memory where that server is as it was.)
                kinds.extend((renamed("smtp") || !Self::outgoing_sign_in_stays(was, now)).then_some("smtp"));
                kinds.extend(renamed(OAUTH_CLIENT).then_some(OAUTH_CLIENT));
                self.forget_secrets(was, &kinds, false);
            }
            if !undone {
                self.forget_favorites(was.id);
            }
        } else if renamed("smtp") {
            // An outgoing server that names a sign-in of its own is its own identity (#1089): a new
            // name for it forgets that password only, never the account's.
            self.forget_secrets(was, &["smtp"], false);
            self.outgoing_passwords.remove(&was.id);
        }
    }

    /// Whether the outgoing server has a sign-in of its own, and the same one at the same server as
    /// before: its password is none of what changed.
    fn outgoing_sign_in_stays(was: &Account, now: &Account) -> bool {
        was.outgoing_own_sign_in
            && now.outgoing_own_sign_in
            && was.outgoing == now.outgoing
            && was.email.trim().eq_ignore_ascii_case(now.email.trim())
            && was.outgoing_login().trim() == now.outgoing_login().trim()
    }

    /// Everything kept in memory for the mailbox that was open is forgotten: another took its place,
    /// or MailCraft's data was removed.
    pub(crate) fn forget_kept_of_mailbox(&mut self) {
        self.subscribed.forget_addresses();
        // (Said of the last one's file: of this one it is said anew.)
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.stays_said = false;
        }
        // (Messages of the last one that waited to be saved: another's are numbered as they come.)
        self.drafts_waiting.clear();
        self.forget_kept(&Whose::Mailbox);
    }

    /// What is kept in memory for accounts that are gone from the open mailbox is forgotten.
    pub(crate) fn forget_gone_sign_ins(&mut self) {
        let here: HashSet<Id> = self.session.mailbox.each_account().map(|a| a.id).collect();
        self.forget_kept(&Whose::AllBut(&here));
    }

    /// `before` signs in as somebody else, or at another server, than it did: the passwords and
    /// sign-ins in memory for it, and for the shared mailboxes and the archive read with it, are
    /// forgotten, and so is what was read or is about to be done with the old one.
    pub(crate) fn forget_changed_sign_in(&mut self, before: &Account) {
        let id = Some(before.id);
        let with_it = |a: &&Account| a.shared_of == id || a.archive_of == id;
        let mut whose: HashSet<Id> = self.session.mailbox.each_account().filter(with_it).map(|a| a.id).collect();
        whose.insert(before.id);
        self.forget_kept(&Whose::SignIns(&whose));
        if !self.session.mailbox.account(before.id).is_some_and(|now| Self::outgoing_sign_in_stays(before, now)) {
            self.outgoing_passwords.remove(&before.id);
        }
        // The automatic replies as the old sign-in's mailbox has them, and a change that waits to
        // go to it; and other people's times as it may see them.
        let waited = whose
            .iter()
            .any(|id| self.session.driver.auto_replies.waiting.contains_key(id) || self.session.driver.auto_replies.held.contains_key(id));
        self.session.driver.auto_replies.forget_accounts(&whose);
        self.session.driver.free_busy.forget_accounts(&whose);
        for id in &whose {
            self.session.auto_replies.remove(id);
        }
        if waited {
            self.status(crate::auto_replies::Unchanged::Unknown.said());
        }
        let theirs = match &self.dialog {
            Some(Dialog::AutomaticReplies(draft)) => whose.contains(&draft.account),
            Some(Dialog::NameChoice(_)) => true,
            _ => false,
        };
        if theirs {
            self.set_dialog(None);
        }
    }

    /// Lets go of what is `whose`. Every field is named: one that is forgotten, or `_` with why it
    /// stays.
    fn forget_kept(&mut self, whose: &Whose) {
        use Changed::{Forgotten, Kept};
        let gone = |id: &Id, changed: Changed| match whose {
            Whose::Mailbox => true,
            Whose::AllBut(here) => *id != 0 && !here.contains(id),
            Whose::SignIns(theirs) => matches!(changed, Forgotten) && theirs.contains(id),
        };
        let MailApp {
            // Forgotten below.
            send_yes,
            passwords,
            outgoing_passwords,
            older_passwords,
            tokens,
            graph_tokens,
            shared_calendar_tokens,
            shared_refused,
            jmap_refused,
            ews_refused,
            ews_unreadable,
            ews_signed_in,
            ews_certificate,
            ews_carried,
            dav_passwords,
            client_secrets,
            secret_cache,
            read_forgotten,
            sync_after_secrets,
            signed_in_grant,
            sync_asking,
            sync_declined,
            categories_put_off,
            smtp_send_waits,
            shared_page_given,
            shared_send_refused,
            archive_reads,
            archive_failed,
            jmap_send_asks,
            organisation_asked,
            address_lists,
            people_picked,
            left_with_changes,
            open_shared,
            secret_read,
            secrets_asked,
            sync_password,
            sync_outgoing_password,
            ews_ask_again,
            password_ask_again,
            shared_next,
            setup_sign_in,
            setup_client,
            resolving,
            address_book,
            favorites_next,
            sync_next,
            mail_only_next,
            alerts,
            reminders,
            // Let go of by `drop_secrets_if_replaced` itself, or by what it calls (`close_dialog_of_the_mailbox`,
            // `clear_jobs_on_replace`, `forget_folder_look`, `forget_graph_switch`, `judge_mailbox`…). An
            // answer for an account that is gone, or signs in otherwise now, is compared with the
            // sign-in it was asked with as it comes (`job_sign_in`).
            dialog: _,
            dialog_next: _,
            asking: _,
            auto_replies: _,
            fetching: _,
            tasks: _,
            rules: _,
            category_sync: _,
            free_busy: _,
            calendar: _,
            ews_calendar: _,
            approvals: _,
            signing_in: _,
            job_sign_ins: _,
            server_searching: _,
            unsubscribing: _,
            owner_chose: _,
            decrypt_dwell: _,
            decrypting: _,
            folder_look: _,
            ews_on_screen: _,
            graph_switch_copy: _,
            graph_switch_outdated: _,
            graph_switch_failures: _,
            graph_switch_quiet: _,
            graph_switch_shown: _,
            graph_switch_tried: _,
            graph_switch_waiting_shown: _,
            unconfirmed: _,
            held: _,
            secrets_opening: _,
            shared_address_judged: _,
            sync_rx: _,
            graph_rx: _,
            graph_pieces: _,
            send_gate: _,
            sync_run: _,
            inbox_run: _,
            inbox_check: _,
            idle: _,
            ews_extra: _,
            graph_after_sign_in: _,
            shared_check_next: _,
            shared_checking: _,
            sync_refused: _,
            graph_pieces_taken: _,
            graph_answered: _,
            graph_signer: _,
            sync_signer: _,
            sync_totals: _,
            graph_problems: _,
            token_retried: _,
            // About the run under way, which was called off: set anew when the next one starts.
            sync_password_kept: _,
            sync_outbox_left: _,
            ews_run_trouble: _,
            ews_run_said: _,
            ews_run_marks: _,
            ews_run_took: _,
            ews_run_follows: _,
            ews_run_stopped: _,
            ews_more: _,
            ews_turn: _,
            ews_push_checked: _,
            ews_extra_checked: _,
            jmap_made: _,
            // They carry the opening of the mailbox (or what the item itself is) and compare it when they are
            // used, or forget themselves at their next look.
            subscribed: _,
            dav: _,
            attached_files: _,
            attached_names: _,
            attachment_selection: _,
            attachment_preview: _,
            pending_attachment_preview: _,
            advanced_search: _,
            advanced_search_held: _,
            later: _,
            file_dialog: _,
            mailbox_encryption: _,
            sign_in_troubles_said: _,
            categories_looked: _,
            remote_pictures: _,
            windows: _,
            read_wait: _,
            encryption_shown: _,
            drawn: _,
            listed_count: _,
            copy_hint: _,
            contact_pictures: _,
            signature_checks: _,
            // Messages being written, by numbers that are never used again; `execute` forgets the drafts.
            quote_auto_edited: _,
            quote_owner_opened: _,
            quote_agent_started: _,
            quote_agent_drafts: _,
            body_focus_wanted: _,
            recipient_focus_wanted: _,
            gifs_arriving: _,
            // What goes on for accounts that were removed, whatever is open: each holds all it needs.
            revoking: _,
            revoking_sign_ins: _,
            google_not_revoked: _,
            microsoft_removed: _,
            ending_sessions: _,
            dav_forgetting: _,
            dav_forget_queue: _,
            dav_forget_refused: _,
            secrets_noted: _,
            // (`forget_kept_of_mailbox` sets it anew: it is the mailbox file's, no account's.)
            #[cfg(not(target_arch = "wasm32"))]
                stays_said: _,
            // (So is this: messages being written, which an account's end leaves as they are.)
            drafts_waiting: _,
            // Words about what happened, which nothing acts on.
            sync_problems: _,
            refused_docs: _,
            logged_problems: _,
            status_msg: _,
            refused: _,
            last_error: _,
            ran: _,
            print_job: _,
            after_save_outcome: _,
            // The program's, this computer's or the window's own.
            session: _,
            trust_anchors_arriving: _,
            row_checks_left: _,
            row_checks_wanted: _,
            security: _,
            ui: _,
            spelling_ignored: _,
            spelling_rev: _,
            services: _,
            integrated_titlebar: _,
            search_text: _,
            search_focus: _,
            search_box_shown: _,
            signature_focus_wanted: _,
            signatures_shown: _,
            date_format_draft: _,
            signature_note: _,
            signature_file_preview: _,
            signature_file_history: _,
            signature_rename: _,
            input_trail: _,
            reveal_selection: _,
            reveal_centered: _,
            list_page_rows: _,
            seal_settings: _,
            settings_seal: _,
            settings_unread: _,
            software_drawing: _,
            own_mailbox: _,
            kept_unconfirmed: _,
            // (Kept with the opening it was counted for: another is counted anew.)
            held_changes: _,
            secrets_trouble: _,
            epoch: _,
            control_epoch: _,
            decrypted_drawn: _,
            decryption_gen: _,
            ews_frame_budget: _,
            control_rx: _,
            shot_token: _,
            queued_shots: _,
            shot_images: _,
            pending_shots: _,
            synthetic: _,
            edit_keys: _,
            edit_keys_waited: _,
            styled: _,
            applied_theme: _,
            motion: _,
            applied_language: _,
            fonts_frames: _,
            frame_ms: _,
            sent_title: _,
            quit_requested: _,
            window_hidden: _,
            in_tray: _,
            wants_main: _,
            data_removed: _,
            data_removal: _,
            autosave: _,
            offer_setup: _,
            offer_graph_switch: _,
            overlay_scroll_bars: _,
            headless_shots: _,
            driven: _,
            fetch_driven: _,
            snooze_last: _,
            follow_up_last: _,
            last_autosave: _,
            unkept_said: _,
            stored_copy: _,
            swap_copied: _,
            draft_saved_at: _,
            saved_rev: _,
            save_progress: _,
            closing_after_save: _,
            close_ready: _,
            close_anyway: _,
            signature_held: _,
            leaving: _,
            after_save: _,
            after_search: _,
            running_after_save: _,
            ctx: _,
            opened_waiting: _,
            shown_zone: _,
            hit: _,
            // About a question on the screen, and an agent's doing in this run: a mark that stays has the owner
            // asked once more, at most.
            logic_began: _,
            secret_at: _,
            agents_input: _,
            question_by_hand: _,
            question_seen: _,
            brought: _,
            send_clicked: _,
            send_answer: _,
            tray_asks: _,
            said_no: _,
            unlisted_drawn: _,
            fetch_agents: _,
            sync_panel: _,
            by_hand: _,
            sender_images: _,
            out_of_sight: _,
            text_selection: _,
            updates: _,
            opening: _,
            reading_ahead: _,
            swapping: _,
        } = self;
        // (A yes to sending one message: asked for again.)
        *send_yes = None;
        // Kept for an account: each says what a changed sign-in does to it; with an account that is gone
        // it always goes.
        passwords.retain(|id, _| !gone(id, Forgotten));
        // (The outgoing server may have a sign-in of its own: `forget_changed_sign_in` says whether it changed.)
        outgoing_passwords.retain(|id, _| !gone(id, Kept));
        tokens.retain(|id, _| !gone(id, Forgotten));
        graph_tokens.retain(|id, _| !gone(id, Forgotten));
        shared_calendar_tokens.retain(|id, _| !gone(id, Forgotten));
        shared_refused.retain(|id, _| !gone(id, Forgotten));
        jmap_refused.retain(|id| !gone(id, Forgotten));
        ews_refused.retain(|id| !gone(id, Forgotten));
        ews_unreadable.retain(|id, _| !gone(id, Forgotten));
        ews_signed_in.retain(|id, _| !gone(id, Forgotten));
        ews_certificate.retain(|id, _| !gone(id, Forgotten));
        ews_carried.retain(|id, _| !gone(id, Forgotten));
        shared_page_given.retain(|id| !gone(id, Forgotten));
        archive_reads.retain(|id, _| !gone(id, Forgotten));
        archive_failed.retain(|id| !gone(id, Forgotten));
        ews_ask_again.take_if(|id| gone(id, Forgotten));
        shared_next.take_if(|id| gone(id, Forgotten));
        address_book.take_if(|book| gone(&book.account(), Forgotten));
        if let Some(asks) = password_ask_again {
            asks.retain(|id| !gone(id, Forgotten));
        }
        // (Each of these five is kept with the server and the user it is for, and used for no other.)
        older_passwords.retain(|(id, _), _| !gone(id, Kept));
        dav_passwords.retain(|(id, _), _| !gone(id, Kept));
        client_secrets.retain(|id, _| !gone(id, Kept));
        signed_in_grant.retain(|id, _| !gone(id, Kept));
        address_lists.retain(|list| !gone(&list.account(), Kept));
        // (A run that waits: of the accounts of this mailbox, one or all of them. What is typed in it is
        // compared with the account as it was then, as it goes on.)
        let all = matches!(whose, Whose::Mailbox);
        sync_after_secrets.retain(|(_, asked_for)| !all && !asked_for.as_ref().is_some_and(|a| gone(&a.id, Kept)));
        // (Questions put or answered, and what is waited for: none is a secret, and the account is
        // still the owner's to be asked about.)
        sync_asking.retain(|id| !gone(id, Kept));
        sync_declined.retain(|id| !gone(id, Kept));
        categories_put_off.retain(|id| !gone(id, Kept));
        smtp_send_waits.retain(|id| !gone(id, Kept));
        shared_send_refused.retain(|id, _| !gone(id, Kept));
        jmap_send_asks.retain(|id| !gone(id, Kept));
        left_with_changes.retain(|id, _| !gone(id, Kept));
        if !matches!(whose, Whose::Mailbox) {
            return;
        }
        // Not kept by account, so that one of them gone or changed takes nothing of it: say beside each why.
        // By the name in the credential store, which holds the address and the server; `forget_secrets`
        // takes an account's out.
        secret_cache.clear();
        read_forgotten.clear();
        // The read of the store and the run under way: what comes of them is compared as it comes.
        (*secret_read, *secrets_asked, *sync_password, *sync_outgoing_password) = (None, None, None, None);
        // An account being set up, which is in no mailbox yet, and its next sign-in.
        (*setup_sign_in, *setup_client) = (None, None);
        (*favorites_next, *sync_next, *mail_only_next) = (false, false, false);
        // Compared with the account's sign-in when the answer comes.
        *resolving = None;
        organisation_asked.clear();
        *open_shared = Default::default();
        // Of messages, people and appointments, not of a sign-in.
        people_picked.clear();
        alerts.forget_shown();
        reminders.forget();
    }
}

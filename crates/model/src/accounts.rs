// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One place to ask which accounts there are, in what order, which one is the default, and what
//! each can do (#775).
//!
//! - [`Mailbox::account_rows`] lists them as the folder pane does, [`Mailbox::default_account_row`]
//!   is the default one, and [`Mailbox::account_row`] is the one with an id. They give
//!   [`AccountRow`]s: an account with what the list says of it.
//! - What an account can do is a `can_…` check of its row, one for each thing, whatever server
//!   does it: a calendar is kept in step through Microsoft, an Exchange server, a calendar server
//!   (CalDAV) or a JMAP server. Whether one item can be changed is the item's to say: a calendar
//!   server's and a JMAP server's calendars are only read in this version, as is a calendar its
//!   owner only lets others read.
//!   Where only Microsoft's server does a thing in this version, its check says yes only of an
//!   account read through Microsoft (with its own sign-in, or for a shared mailbox the sign-in of
//!   the account it is opened through): that is the check's to know, not its caller's. The facts
//!   the checks answer from are worked out in one place each, so no two of them contradict each
//!   other, whatever a file says of an account.
//! - [`Mailbox::suitable_account`] picks the account to do something with when none is named.
//! - What an account is called is [`AccountRow::name_or_address`], and where two of one name must
//!   be told apart [`AccountRow::address_or_name`].
//! - Whose an address is: [`AccountRow::is_own_address`], [`Mailbox::account_row_with_own_address`],
//!   [`Mailbox::is_owners`] and [`Mailbox::owners_addresses`].
//! - Which accounts go together: the account whose sign-in reads a shared mailbox or an online
//!   archive is [`AccountRow::sign_in_account`], an account's shared mailboxes are
//!   [`Mailbox::shared_mailbox_rows`], and what goes with it when it is removed is
//!   [`Mailbox::rows_removed_with`].
//!
//! New code that needs one of these yes-or-nos asks here, and doesn't look at [`Account::kind`]
//! or [`Account::oauth`] to find out. Some checks list, under "To move here (#775)", older code
//! that works the same thing out its own way: the places to compare when that code moves to the
//! check. Code that speaks to a server reads [`Account::kind`] and that server's settings, which
//! it needs anyway. Whether the owner has given a sign-in the permission a thing needs, or
//! whether something has been read from the server yet, is the caller's to check:
//!
//! ```
//! # let mailbox = mailcraft_model::Mailbox::default();
//! # let in_view: Option<mailcraft_model::Id> = None;
//! use mailcraft_model::AccountRow;
//! let names: Vec<&str> = mailbox.account_rows().into_iter().map(|row| row.account().name.as_str()).collect();
//! let default = mailbox.account_rows().into_iter().find(|row| row.is_default());
//! // The accounts with to-dos kept by their server.
//! let todo = mailbox.account_rows().into_iter().filter(AccountRow::can_sync_tasks);
//! // The account in view if its calendar is kept in step with a server, else the first that is.
//! let calendar = mailbox.suitable_account(in_view, AccountRow::can_sync_calendar);
//! # let _ = (names, default, todo.count(), calendar);
//! ```

use std::collections::HashSet;
use std::ops::Deref;

use crate::{Account, AccountKind, Id, Mailbox, OAuthProvider, mailbox_address};

/// One account of the list: the account itself (its fields read as the account's: `row.id`,
/// `row.email`), and what the list of accounts says of it. It is worked out when the row is made
/// and borrows nothing else of the mailbox but the account whose sign-in reads it
/// ([`AccountRow::sign_in_account`]). The mailbox can't change while a row is borrowed from it.
#[derive(Clone, Copy, Debug)]
pub struct AccountRow<'a> {
    account: &'a Account,
    is_default: bool,
    /// The account whose sign-in reads it: itself; for a shared mailbox the account it is opened
    /// through, while that one is here and can open one; for an online archive its account, while
    /// that one is here and can have one.
    reader: Option<&'a Account>,
    /// Whether it is a shared mailbox with one of its calendars ticked.
    has_ticked_calendar: bool,
    /// Whether its JMAP or contacts server (CardDAV) has listed an address book of it.
    has_address_book: bool,
    /// Whether it is a JMAP account of its own whose JMAP server has listed a calendar of it. Not
    /// one at an address ([`crate::remote::at_address`]): that is a calendar server's, whatever
    /// its settings have of it.
    has_jmap_calendar: bool,
    /// The account whose rules are its rules ([`Mailbox::rules_owner`]).
    rules_owner: Id,
    /// Whether the owner can make it the default account ([`Mailbox::default_refusal`]).
    can_be_default: bool,
}

/// Whether `account` signs in with Microsoft itself: an IMAP or a Microsoft account whose sign-in
/// is Microsoft's, or one of this computer's that keeps such a sign-in (as an IMAP account does
/// once both its servers are cleared on its page; its calendar, to-dos and contacts are still kept
/// through Microsoft). Never a shared mailbox (the account it is opened through signs in for it),
/// never one linked through GNOME Online Accounts (GNOME keeps its sign-in, and nothing of it is
/// read through Microsoft here), and never an account of another kind (JMAP, Exchange server,
/// Zimbra or unknown), whatever sign-in it has.
fn signs_in_with_microsoft(account: &Account) -> bool {
    !account.is_shared()
        && account.goa.is_none()
        && matches!(account.kind, AccountKind::Local | AccountKind::Imap | AccountKind::Microsoft)
        && account.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Microsoft)
}

/// Whether `account` is an Exchange server account of its own whose server settings can be used
/// ([`crate::EwsServer::problem`]): its calendar and contacts are kept in step through that
/// server (Exchange Web Services, #962), and its automatic replies set there (#2110). Not a shared
/// mailbox nor an online archive, which have no server of their own.
fn has_own_exchange_server(account: &Account) -> bool {
    account.kind == AccountKind::Exchange
        && !account.is_shared()
        && !account.is_archive()
        && account.ews.as_ref().is_some_and(|server| server.problem().is_none())
}

/// Whether `account` has a calendar server (CalDAV, #209) set with a calendar home, and is one
/// that may have one ([`Account::may_have_dav`]: what a file gives any other is never used).
fn has_calendar_server(account: &Account) -> bool {
    account.may_have_dav() && account.dav.as_ref().is_some_and(|dav| !dav.calendar_homes.is_empty())
}

/// Whether the mail of `account` goes through Microsoft's server (Microsoft Graph): an account of
/// the Microsoft kind, a shared mailbox too. Not an IMAP account that signs in with Microsoft.
fn has_mail_on_microsoft(account: &Account) -> bool {
    account.kind == AccountKind::Microsoft
}

/// Whether another person's calendar can be opened under `account`: it signs in with Microsoft at
/// a work or school (Microsoft has none for a personal account, Outlook.com).
fn opens_others_calendars(account: &Account) -> bool {
    signs_in_with_microsoft(account) && !account.oauth.as_ref().is_some_and(|o| o.is_personal(&account.email))
}

/// Whether a shared mailbox can be opened under `account`: its mail goes through Microsoft's
/// server, and other people's calendars can be opened under it.
fn opens_shared_mailboxes(account: &Account) -> bool {
    has_mail_on_microsoft(account) && opens_others_calendars(account)
}

/// Whether `email` is the own address of `account`: the spaces round it and the letter case don't
/// count, and an empty one is nobody's.
fn is_own_address_of(account: &Account, email: &str) -> bool {
    let email = email.trim();
    !email.is_empty() && email.eq_ignore_ascii_case(account.email.trim())
}

impl<'a> AccountRow<'a> {
    /// The row of `account`, which is one of `mailbox`'s.
    fn new(mailbox: &'a Mailbox, account: &'a Account) -> Self {
        // (The account in its place, not its id: until [`Mailbox::repair`] gives them their own,
        // two accounts of a file may have one id.)
        let is_default = mailbox.default_account().is_some_and(|default| std::ptr::eq(default, account));
        let reader = match account.shared_of {
            Some(owner) => mailbox
                .account(owner)
                .filter(|_| owner != account.id && has_mail_on_microsoft(account) && mailbox_address(&account.email).is_some())
                .filter(|owner| opens_shared_mailboxes(owner)),
            // (An online archive has no sign-in of its own: its account's reads it.)
            None if account.is_archive() => mailbox.archive_owner(account.id),
            None => Some(account),
        };
        // (The calendars and the address books are gone through only for an account whose check asks
        // about them, not for the row of any other account.)
        let has_ticked_calendar = account.is_shared() && mailbox.calendars.iter().any(|c| c.origin.account == account.id && c.visible);
        let has_address_book = mailbox.has_address_book(account);
        let has_jmap_calendar = account.kind == AccountKind::Jmap
            && !account.is_shared()
            && mailbox.calendars.iter().any(|c| c.origin.account == account.id && !crate::remote::at_address(&c.origin.id));
        let rules_owner = mailbox.rules_owner(account.id);
        let can_be_default = mailbox.default_refusal(account).is_none();
        AccountRow { account, is_default, reader, has_ticked_calendar, has_address_book, has_jmap_calendar, rules_owner, can_be_default }
    }

    /// Whether it signs in with Microsoft itself ([`signs_in_with_microsoft`]).
    fn signs_in(&self) -> bool {
        signs_in_with_microsoft(self.account)
    }

    /// Whether its mail goes through Microsoft's server and there is a sign-in to read it with:
    /// its own, or for a shared mailbox that of the account it is opened through.
    fn has_mail_read_from_microsoft(&self) -> bool {
        has_mail_on_microsoft(self.account) && self.reader.is_some_and(signs_in_with_microsoft)
    }

    /// The account itself, for as long as the mailbox is borrowed.
    pub fn account(self) -> &'a Account {
        self.account
    }

    /// Whether it is the default account ([`Mailbox::default_account`]).
    pub fn is_default(&self) -> bool {
        self.is_default
    }

    /// Whether a server keeps it ([`AccountKind::has_server`]): not one of this computer's, and not
    /// of a kind this version doesn't know.
    pub fn has_server(&self) -> bool {
        self.account.kind.has_server()
    }

    /// Whether a Send/Receive can send the mail that waits in its Outbox: an account of a kind
    /// that sends ([`AccountKind::sends_mail`]), with a sign-in to send it with
    /// ([`AccountRow::sign_in_account`]; for a Microsoft account, one that signs in with Microsoft),
    /// and for an IMAP account an outgoing server. So not a shared mailbox whose account can't read
    /// it, and not an online archive, which has no Outbox: its account sends. (Whether new mail
    /// waits in its Outbox at all is its kind's to say: [`AccountKind::sends_mail`].)
    pub fn can_send_mail(&self) -> bool {
        let reached = if has_mail_on_microsoft(self.account) { self.has_mail_read_from_microsoft() } else { self.reader.is_some() };
        let has_outgoing = self.account.kind != AccountKind::Imap || self.account.outgoing.is_some();
        self.account.kind.sends_mail() && !self.account.is_archive() && reached && has_outgoing
    }

    /// Whether its mail to keep offline can be set here: how far back its mail is kept in full,
    /// with older mail as headers and a preview ([`AccountKind::keeps_offline_window`], an IMAP
    /// account's too since #653). Not for a shared mailbox, which has no window of its own to set
    /// ([`Mailbox::keep_offline_of`]), nor for an online archive, which has no settings to change
    /// here ([`AccountRow::can_change_settings`]).
    /// To move here (#775): File › Info (`crates/ui-egui/src/backstage.rs`, `info`), which asks
    /// `has_offline_window() && !is_shared()` and, apart, whether it is an IMAP account;
    /// `AccountSetup::edit` (`crates/ui-egui/src/account_setup.rs`) and `account_of` in
    /// `crates/engine/src/cmd/offline.rs`, which ask `keeps_offline_window() && !is_shared()` and
    /// take an online archive; `offline_freed` in `crates/mobile/src/settings.rs`, which asks
    /// `has_offline_window() && !is_shared()` and takes an online archive; `keepOffline` in `edit`
    /// (`crates/engine/src/cmd/account.rs`) and `set_keep_offline` in the phone's settings, which
    /// ask only whether it is a shared mailbox; and `own_account` and the phone's defaults in
    /// `crates/mobile/src/limits.rs`, which ask for a Microsoft account only.
    pub fn can_limit_offline_mail(&self) -> bool {
        self.account.kind.keeps_offline_window() && !self.account.is_shared() && !self.account.is_archive()
    }

    /// What a menu or a list calls it: its account name (Account Settings › Account name), or its
    /// address while the name is empty (#1017); empty while it has neither. Both without the
    /// spaces round them. (The folder pane's heading is its name alone.) Not for an online archive,
    /// whose name is the one it is kept under, never shown: the window names it in its own
    /// language (#1818).
    pub fn name_or_address(&self) -> &'a str {
        let name = self.account.name.trim();
        if name.is_empty() { self.account.email.trim() } else { name }
    }

    /// What it is called where two accounts of one name must be told apart: its address, and its
    /// name while it has none. Empty while it has neither.
    pub fn address_or_name(&self) -> &'a str {
        let email = self.account.email.trim();
        if email.is_empty() { self.account.name.trim() } else { email }
    }

    /// Whether `email` is its own address: the spaces round it and the letter case don't count,
    /// and an empty one is nobody's. Its other sender addresses aren't its own
    /// ([`Account::is_own`] counts its aliases). [`Mailbox::is_own_address`] asks it of every account.
    pub fn is_own_address(&self, email: &str) -> bool {
        is_own_address_of(self.account, email)
    }

    /// The account whose sign-in reads it: itself (which may have no sign-in: one of this
    /// computer's); for a shared mailbox, the account it is opened through; for an online archive,
    /// its account ([`Mailbox::archive_owner`]). `None` for a shared mailbox whose owner is gone,
    /// is itself or can't open one, and for one that can't be read: of another kind, or whose
    /// address isn't an address; and for an online archive whose account is gone or can't have one.
    /// ([`Mailbox::owner_of`] asks less of a shared mailbox's owner.)
    pub fn sign_in_account(&self) -> Option<&'a Account> {
        self.reader
    }

    /// The account whose Safe Senders and Blocked Senders, and whose categories, its mail goes by
    /// ([`Mailbox::junk_owner`]): itself, or for a shared mailbox the account it names, which may
    /// be gone ([`AccountRow::sign_in_account`] is `None` then).
    pub fn junk_owner(&self) -> Id {
        self.account.shared_of.unwrap_or(self.account.id)
    }

    /// Whether its calendar can be kept in step with a server: through Microsoft when it signs in
    /// with Microsoft, or when it is a shared mailbox with a calendar that was ticked (#70), read
    /// with the sign-in of the account it is opened through; through its Exchange server (#962);
    /// through a calendar server set for it (CalDAV, #209); or through its JMAP server once that
    /// has listed a calendar of it (#1072). This version only reads a calendar server's and a JMAP
    /// server's calendars. Whether a calendar can be changed is its own to say
    /// ([`crate::Calendar::can_edit`]); whether the sign-in has given the permission for it, and
    /// whether the host runs that server's synchronisation, is the caller's to check.
    pub fn can_sync_calendar(&self) -> bool {
        self.signs_in()
            || (self.account.is_shared() && self.has_ticked_calendar && self.reader.is_some())
            || has_own_exchange_server(self.account)
            || has_calendar_server(self.account)
            || self.has_jmap_calendar
    }

    /// Whether its to-dos can be kept in step with its server ([`Account::keeps_tasks`], of an
    /// account that signs in with Microsoft).
    pub fn can_sync_tasks(&self) -> bool {
        self.signs_in() && self.account.keeps_tasks()
    }

    /// Whether its contacts can be kept in step with a server ([`Account::keeps_contacts`]):
    /// through Microsoft, of an account that signs in with Microsoft; through its Exchange server, one
    /// that can be used (#962);
    /// or its JMAP server or contacts server (CardDAV) once that has listed an address book of it
    /// (one that keeps none has nowhere to put a contact).
    pub fn can_sync_contacts(&self) -> bool {
        (self.account.keeps_contacts() && (self.signs_in() || has_own_exchange_server(self.account))) || self.has_address_book
    }

    /// Whether the Favorites of its owner's Outlook can be read from its server. Whether they are
    /// is the owner's choice too.
    pub fn can_fetch_favorites(&self) -> bool {
        self.signs_in()
    }

    /// Whether the working hours its mailbox has set can be read from its server.
    pub fn can_fetch_working_hours(&self) -> bool {
        self.signs_in()
    }

    /// Whether its automatic replies can be read and set on its server: it signs in with
    /// Microsoft, or it is an Exchange server account of its own whose server can be used (#2110).
    /// To move here (#775): `can_reply` in `crates/engine/src/cmd/auto_replies.rs`, which, of an
    /// account that is neither a shared mailbox nor an Exchange server account, asks only that it
    /// has a Microsoft sign-in and isn't a JMAP account.
    pub fn can_set_auto_replies(&self) -> bool {
        self.signs_in() || has_own_exchange_server(self.account)
    }

    /// Whether its server can be asked when a meeting's attendees are free or busy: it signs in
    /// with Microsoft at a work or school, as for opening another person's calendar. Microsoft
    /// doesn't answer it for a personal account (Outlook.com).
    pub fn can_see_attendees_free_busy(&self) -> bool {
        opens_others_calendars(self.account)
    }

    /// Whether its rules can be kept in step with its server (#566): its mail goes through
    /// Microsoft's server and it signs in itself, so not a shared mailbox, whose mail the rules
    /// leave alone. ([`Mailbox::keeps_rules`] asks no sign-in.)
    pub fn can_sync_rules(&self) -> bool {
        self.signs_in() && has_mail_on_microsoft(self.account)
    }

    /// Whether its own list of categories can be kept in step with its server (#661): as its rules.
    /// A shared mailbox uses the list of the account it is opened through. Whether the list has
    /// been read from the server yet (`Mailbox::synced_categories`) is the caller's to check.
    pub fn can_sync_categories(&self) -> bool {
        self.signs_in() && has_mail_on_microsoft(self.account)
    }

    /// Whether its mail can be searched on its server: its mail goes through Microsoft's server,
    /// and there is a sign-in to read it with, for a shared mailbox while the account it is opened
    /// through is here.
    pub fn can_search_mail_on_server(&self) -> bool {
        self.has_mail_read_from_microsoft()
    }

    /// Whether another person's calendar can be opened by address under it: it signs in with
    /// Microsoft, at a work or school. Its calendar is read from Microsoft whatever keeps its mail.
    pub fn can_open_shared_calendar(&self) -> bool {
        opens_others_calendars(self.account)
    }

    /// Whether a shared mailbox can be opened under it: its mail goes through Microsoft's server,
    /// and other people's calendars can be opened under it.
    pub fn can_open_shared_mailbox(&self) -> bool {
        opens_shared_mailboxes(self.account)
    }

    /// Whether it can switch to Microsoft Graph ([`Account::on_imap_with_microsoft`], of an
    /// account that signs in with Microsoft): it signs in with Microsoft and is kept in step by IMAP.
    pub fn can_switch_to_graph(&self) -> bool {
        self.signs_in() && self.account.on_imap_with_microsoft()
    }

    /// Whether it has rules of its own, shown and changed here: not a shared mailbox (whose mail
    /// the rules leave alone), nor an online archive (whose rules are its owner's,
    /// [`Mailbox::rules_owner`]), nor an account a newer MailCraft added
    /// ([`AccountKind::Unknown`]), whose rules this version can't tell.
    /// To move here (#775): `has_rules` of the Rules dialog in `crates/ui-egui/src/forms.rs`, asked
    /// through `rule_accounts` and `first_with_rules`, also when Create Rule… and Always Move
    /// Messages From This Sender fill the dialog (`offer_from_message`, `fill_from_message`).
    /// Asked of the account a new rule is for: those menu items in `rules_menu`
    /// (`crates/ui-egui/src/ribbon.rs`), which grey them for a shared mailbox's message, and
    /// `rule_account` and `rule_from_message` in `crates/engine/src/cmd/rules.rs`. The menu items
    /// and the engine's commands treat a shared mailbox in their own ways, and refuse no account a
    /// newer MailCraft added. `has_rules` takes an online archive, which `rule_accounts` leaves out
    /// through [`Mailbox::accounts_in_order`] and `first_with_rules` doesn't.
    pub fn can_have_rules(&self) -> bool {
        !self.account.is_shared() && !self.account.is_archive() && self.account.kind != AccountKind::Unknown
    }

    /// Whether its signatures can be chosen here: not for an account a newer MailCraft added
    /// ([`AccountKind::Unknown`]), which keeps them as its file has them.
    /// To move here (#775): the `kind != AccountKind::Unknown` tests in
    /// `crates/engine/src/cmd/signature.rs` and in `crates/ui-egui/src/signatures.rs` (`defaults`).
    pub fn can_have_signatures(&self) -> bool {
        self.account.kind != AccountKind::Unknown
    }

    /// Whether its settings can be changed here: not for an online archive, which has none to
    /// change here (File › Info doesn't list one, and `account.edit` finds its address taken by
    /// its account), nor for an account a newer MailCraft added ([`AccountKind::Unknown`]), whose
    /// settings are written back as its file has them.
    /// To move here (#775): `edit` in `crates/engine/src/cmd/account.rs`, and in the window
    /// `AccountSetup::edit` (`crates/ui-egui/src/account_setup.rs`, where `newer` also says why)
    /// and the conversation question in `dialogs.rs`. Its `settable` also asks for an address,
    /// and today offers "Don't ask again" for an online archive's conversation, which
    /// `account.edit` then refuses.
    pub fn can_change_settings(&self) -> bool {
        !self.account.is_archive() && self.account.kind != AccountKind::Unknown
    }

    /// Whether a calendar and contacts server (CalDAV, CardDAV) can be set for it
    /// ([`Account::may_have_dav`]): an IMAP, JMAP or Exchange server account of its own, not a
    /// shared mailbox nor an online archive. What a file sets for any other account is never used.
    /// Its contacts server is read only for an IMAP account whose contacts no other server keeps
    /// ([`Account::may_have_contacts_in_dav`]). Whether the host has switched the feature on
    /// (`Session::dav_enabled`) is the caller's to check.
    /// To move here (#775): `may_have` in `crates/engine/src/cmd/dav_account.rs` and its callers in
    /// `crates/ui-egui/src/dav_settings.rs` and `dialogs.rs`; [`Account::may_have_dav`] in
    /// `crates/engine/src/cmd/dav_sync.rs`, in `dav_changed` (`crates/engine/src/session.rs`, asked
    /// of the mailbox as it was before a command), and in `crates/ui-egui/src/dav_password_ask.rs`
    /// and `dav_secret_read.rs`. (In `crates/engine/src/cmd/account.rs`, `apply_fields`, which
    /// `account.add` and `account.edit` go through, asks it of the account it is making or
    /// changing, before and after the change, which no row reads; and `servers_text` of an account
    /// that may have no row.)
    pub fn can_have_dav_server(&self) -> bool {
        self.account.may_have_dav()
    }

    /// Whether it can send from other addresses of its own ([`Account::takes_sender_addresses`]):
    /// an IMAP account, which sends through SMTP, and not a shared mailbox.
    /// To move here (#775): `crates/engine/src/cmd/senders.rs` (`list`, `set`) and
    /// `crates/ui-egui/src/account_setup/senders.rs` (`Senders::of`).
    pub fn can_have_sender_addresses(&self) -> bool {
        self.account.takes_sender_addresses()
    }

    /// Whether a message it sends can be Digitally signed: its mail goes from here (IMAP and SMTP,
    /// Microsoft Graph, Exchange Web Services). A JMAP account sends, but nothing signs what it
    /// sends yet; one of this computer's sends nothing off this computer. Whether it has a key is
    /// the caller's to check.
    /// To move here (#775): `mailcraft_engine::cmd::signing::can_sign`, and its callers in the
    /// engine and in `crates/ui-egui/src/account_setup.rs` and `digital_signatures.rs`.
    pub fn can_sign(&self) -> bool {
        matches!(self.account.kind, AccountKind::Imap | AccountKind::Microsoft | AccountKind::Exchange)
    }

    /// Whether a message it sends can be Encrypted: as [`AccountRow::can_sign`].
    /// To move here (#775): `mailcraft_engine::cmd::encrypting::can_encrypt` and its callers.
    pub fn can_encrypt(&self) -> bool {
        self.can_sign()
    }

    /// Whether its Inbox has Gmail's categories (#911): a Gmail account of its own, whose mail is
    /// on Gmail's servers ([`Account::is_gmail`]), not a shared mailbox. Whether the folder pane
    /// shows them is the owner's choice too ([`Account::shows_gmail_categories`]).
    /// To move here (#775): `!is_shared() && is_gmail()` in `crates/engine/src/gmail.rs`
    /// (`moves_offered`, `why_not_movable`), and with the owner's choice in `has_categories` and
    /// `offered` there; `is_gmail()` in `crates/engine/src/arrivals.rs`, in `account.list`
    /// (`crates/engine/src/cmd/account.rs`) and in `AccountSetup::edit`
    /// (`crates/ui-egui/src/account_setup.rs`).
    pub fn has_gmail_categories(&self) -> bool {
        !self.account.is_shared() && self.account.is_gmail()
    }

    /// Whether mail of its Inbox can be moved between Gmail's categories (#911): it has them
    /// ([`AccountRow::has_gmail_categories`]) and signs in with Google, whose token Gmail's API
    /// takes ([`Account::moves_gmail_categories`]). Whether such moves are switched on is the
    /// caller's to check.
    /// To move here (#775): `crates/engine/src/gmail.rs` (`moves_offered`, `why_not_movable`) and
    /// `gmail_moves_go` in `crates/engine/src/cmd/account.rs`.
    pub fn can_move_gmail_categories(&self) -> bool {
        !self.account.is_shared() && self.account.moves_gmail_categories()
    }

    /// Whether the rules act on its mail at all, whichever way they are run
    /// ([`Mailbox::rules_reach`]): not on a shared mailbox's, which the rules leave alone (#566).
    /// An online archive's mail is acted on by its account's rules ([`AccountRow::rules_owner`]).
    /// To move here (#775): the callers of [`Mailbox::rules_reach`] outside the model, in
    /// `crates/engine/src/agent.rs` and `cmd/rules.rs` (`run`), and `crates/ui-egui/src/lib.rs`
    /// (Run Rules Now) and `nav.rs` (the folder's menu).
    pub fn can_run_rules(&self) -> bool {
        !self.account.is_shared()
    }

    /// The account whose rules are its rules ([`Mailbox::rules_owner`], #2276): itself, or for an
    /// online archive the account it is the archive of, while that one is here and can have one.
    /// To move here (#775): the callers of [`Mailbox::rules_owner`] outside the model, in
    /// `crates/engine/src/agent.rs`, `agent/bind.rs` and `cmd/rules.rs`, and
    /// `crates/ui-egui/src/forms.rs` and `ribbon.rs`; and `own_account` in
    /// `crates/engine/src/cmd/rules.rs`, which takes a shared mailbox to the account it is opened
    /// through too.
    pub fn rules_owner(&self) -> Id {
        self.rules_owner
    }

    /// Whether the owner can make it the default account, which new mail is written from: one of
    /// the owner's own accounts, not a shared mailbox nor an online archive, that sends mail
    /// ([`Mailbox::default_refusal`] says why not). Until the owner makes one the default, the
    /// first added is, whatever it can do ([`AccountRow::is_default`]).
    /// To move here (#775): `crates/ui-egui/src/backstage.rs` (`info`: the Set as default link).
    pub fn can_be_default(&self) -> bool {
        self.can_be_default
    }

    /// Whether its new mail is the owner's new mail, for new-mail alerts and the tray's unread
    /// mark. An account of the owner's own whose mail a server keeps: not a shared mailbox, not
    /// an online archive, which only holds mail moved there ([`Mailbox::counts_as_new_mail`]), not
    /// one of this computer's, nor one a newer MailCraft added. Whether the owner has turned its
    /// alerts off, or down to Gmail's Primary mail, is the caller's to check.
    /// To move here (#775): `own` in `crates/engine/src/arrivals.rs` and `has_unread` in
    /// `apps/mailcraft/src/tray.rs`, which ask the same with [`Mailbox::counts_as_new_mail`]; and
    /// the Desktop mail alerts switch in `AccountSetup::edit`
    /// (`crates/ui-egui/src/account_setup.rs`), which an online archive's settings show too.
    pub fn can_alert_new_mail(&self) -> bool {
        !self.account.is_shared() && !self.account.is_archive() && self.account.kind.has_server()
    }

    /// Whether it can have an online archive (#1818): an Exchange server account of its own, not a
    /// shared mailbox nor an online archive itself, as [`Mailbox::add_archive`] asks.
    /// To move here (#775): the conditions in [`Mailbox::add_archive`] and
    /// [`Mailbox::archive_owner`]; `archive_holder` (Hide and Show Online Archive, asked of the
    /// archive's account) and `take_archive` in `crates/engine/src/cmd/ews_mail.rs`; and the
    /// account part of `archive_hidden` in `crates/ui-egui/src/nav.rs`.
    pub fn can_have_online_archive(&self) -> bool {
        self.account.kind == AccountKind::Exchange && !self.account.is_shared() && !self.account.is_archive()
    }

    /// Whether its organisation's address list can be searched (People's Address Book, #1262): an
    /// Exchange server account whose server settings can be used ([`crate::EwsServer::problem`]),
    /// and an online archive through its account's.
    /// To move here (#775): `has_address_list` in `crates/engine/src/cmd/ews_mail.rs`, which
    /// `crates/engine/src/cmd/people.rs` asks.
    pub fn has_address_list(&self) -> bool {
        let holder = if self.account.is_archive() { self.reader } else { Some(self.account) };
        self.account.kind == AccountKind::Exchange && holder.and_then(|h| h.ews.as_ref()).is_some_and(|server| server.problem().is_none())
    }

    /// Whether a message in it can be answered with a reaction (#1544), a small message sent as its
    /// mail is (one of this computer's files it in Sent Items): one of this computer's, an IMAP or
    /// a JMAP account. Not a Microsoft or Exchange server account, whatever its server could do on
    /// its own.
    /// To move here (#775): `why_not` in `crates/engine/src/cmd/react.rs`.
    pub fn can_send_reactions(&self) -> bool {
        matches!(self.account.kind, AccountKind::Local | AccountKind::Imap | AccountKind::Jmap)
    }
}

impl Deref for AccountRow<'_> {
    type Target = Account;

    fn deref(&self) -> &Account {
        self.account
    }
}

impl Mailbox {
    /// Each account there is, once, in no order to show: shared mailboxes, online archives and those of a kind
    /// this version doesn't know too. For what must leave none out, as who signs in where and what is
    /// kept for it; what is shown or chosen from asks [`Mailbox::account_rows`].
    pub fn each_account(&self) -> impl Iterator<Item = &Account> {
        self.accounts.iter()
    }

    /// The accounts in the order the folder pane lists them ([`Mailbox::accounts_in_order`]), as
    /// rows. Each account is listed once, whatever it is or can do: a caller filters the rows. An
    /// online archive is not listed: the folder pane shows it under its account, and
    /// [`Mailbox::account_row`] gives a row for it. (Where two accounts have one id, until
    /// [`Mailbox::repair`] gives them their own, one may be missing or listed twice.)
    pub fn account_rows(&self) -> Vec<AccountRow<'_>> {
        self.accounts_in_order().into_iter().map(|a| AccountRow::new(self, a)).collect()
    }

    /// The default account ([`Mailbox::default_account`]) as a row, whatever it is or can do.
    pub fn default_account_row(&self) -> Option<AccountRow<'_>> {
        self.default_account().map(|a| AccountRow::new(self, a))
    }

    /// The account `id` ([`Mailbox::account`]) as a row: an online archive too, which
    /// [`Mailbox::account_rows`] leaves out.
    pub fn account_row(&self, id: Id) -> Option<AccountRow<'_>> {
        self.account(id).map(|a| AccountRow::new(self, a))
    }

    /// Whether the JMAP server or the contacts server (CardDAV) of `account` has listed an address
    /// book of it; never of an account of another kind. [`AccountRow::can_sync_contacts`] says
    /// whether an account's contacts can be kept in step; this is for leaving out, without making
    /// their rows, the accounts of these servers that have none.
    pub fn has_address_book(&self, account: &Account) -> bool {
        (account.kind == AccountKind::Jmap || account.contacts_in_dav()) && self.contact_folders.iter().any(|f| f.account == account.id)
    }

    /// The shared mailboxes opened through `account`, in the order they were added
    /// ([`Mailbox::shared_mailboxes`]), as rows. Those that name it, whether or not its sign-in
    /// reads them ([`AccountRow::sign_in_account`] says that): they go with it when it is removed.
    pub fn shared_mailbox_rows(&self, account: Id) -> Vec<AccountRow<'_>> {
        self.shared_mailboxes(account).into_iter().map(|a| AccountRow::new(self, a)).collect()
    }

    /// What [`Mailbox::remove_account`] removes with `account`, as rows: the account, then its
    /// online archive, then, in the order they were added, the shared mailboxes opened through it
    /// (whether or not the folder pane lists them under it) and, until [`Mailbox::repair`] gives
    /// them ids of their own, another account with its id. Empty when there is no such account.
    pub fn rows_removed_with(&self, account: Id) -> Vec<AccountRow<'_>> {
        let Some(row) = self.account_row(account) else { return Vec::new() };
        let goes =
            |a: &&Account| !std::ptr::eq(*a, row.account) && (a.id == account || a.archive_of == Some(account) || a.shared_of == Some(account));
        let mut going: Vec<&Account> = self.accounts.iter().filter(goes).collect();
        // (Its online archive first, then its shared mailboxes in the order they were added.)
        going.sort_by_key(|a| a.archive_of != Some(account));
        std::iter::once(row).chain(going.into_iter().map(|a| AccountRow::new(self, a))).collect()
    }

    /// Every account down the folder pane ([`Mailbox::accounts_in_order`]), then all of them again
    /// for those the pane's rows leave out: the online archives and, until [`Mailbox::repair`]
    /// gives them ids of their own, one of two accounts with one id.
    fn every_account(&self) -> impl Iterator<Item = &Account> {
        self.accounts_in_order().into_iter().chain(self.accounts.iter())
    }

    /// The account whose own address is `email` ([`AccountRow::is_own_address`]), as a row: the
    /// first down the folder pane, of any kind, a shared mailbox too (an online archive, which has
    /// its account's address, comes after that account). Moving accounts in the pane changes which
    /// of two with one address it is. Another account's sender address isn't it: several may send
    /// from one.
    pub fn account_row_with_own_address(&self, email: &str) -> Option<AccountRow<'_>> {
        self.every_account().find(|a| is_own_address_of(a, email)).map(|a| AccountRow::new(self, a))
    }

    /// Whether `email` is one of the owner's addresses: an account's own, a shared mailbox's too,
    /// or one of the aliases an account uses ([`Account::is_own`]); never a send-as address. Mail to any of them
    /// is mail to the owner; which one a reply goes out from is not this function's to say.
    /// [`Mailbox::is_own_address`] leaves the sender addresses out. Each account is looked at: for
    /// many addresses, take [`Mailbox::owners_addresses`] once.
    pub fn is_owners(&self, email: &str) -> bool {
        self.accounts.iter().any(|a| a.is_own(email))
    }

    /// The owner's addresses ([`Mailbox::is_owners`]), each once whatever its letter case: each
    /// account's own and then its aliases, account by account down the folder pane, and
    /// last those of the accounts the pane's rows leave out.
    pub fn owners_addresses(&self) -> impl Iterator<Item = &str> {
        let mut seen = HashSet::new();
        self.every_account().flat_map(Account::own_addresses).filter(move |address| seen.insert(address.to_ascii_lowercase()))
    }

    /// The account to do something with when none is named: `preferred` (the account in view, say)
    /// when `is_suitable` says yes of it, else the first down the folder pane
    /// ([`Mailbox::account_rows`]) of which it does. `None` when it says yes of none. An online
    /// archive comes back only as `preferred`. When any account will do, the default one is
    /// [`Mailbox::default_account_row`].
    pub fn suitable_account<'a>(&'a self, preferred: Option<Id>, is_suitable: impl Fn(&AccountRow<'a>) -> bool) -> Option<AccountRow<'a>> {
        let preferred = preferred.and_then(|id| self.account_row(id)).filter(|row| is_suitable(row));
        preferred.or_else(|| self.account_rows().into_iter().find(|row| is_suitable(row)))
    }
}

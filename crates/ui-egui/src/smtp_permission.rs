// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A personal Microsoft account's mail goes over SMTP (#2603): Microsoft takes what such an account
//! sends through Graph and then bounces it. An older sign-in doesn't cover sending that way
//! (`SMTP.Send`): the first run that has mail to send finds so, its Outbox waits (nothing goes
//! through Graph instead), and the owner is put the one question for an older sign-in once
//! ([`crate::server_sync`], `ui.allowSync`), whose page asks for it. After the yes, the account's
//! Send/Receive runs and the mail goes. A question that went away unanswered is not put again by
//! itself in this session: the status line says the mail waits, and File › Info has Ask again.

use mailcraft_model::Id;
use serde_json::json;

use crate::MailApp;
use crate::server_sync::Perm;

impl MailApp {
    /// A run of `account` found its mail can't go over SMTP until the owner allows it: asked, once
    /// a session, when nothing else is on screen. What the status line says when it wasn't asked.
    pub(crate) fn smtp_send_needs_permission(&mut self, account: Id) -> Option<String> {
        // (Only an account that sends that way: no other is asked about it.)
        if !self.smtp_on_page(account) {
            return None;
        }
        self.smtp_send_waits.insert(account);
        let asked = self.dialog.is_none() && self.signing_in.is_none() && self.ask_sync(account);
        (!asked).then(|| tl!("Mail waits in the Outbox: sending it needs your permission. File › Info › Ask again").to_string())
    }

    /// Whether `account`'s mail waits for the owner's permission to go over SMTP.
    pub(crate) fn smtp_send_waiting(&self, account: Id) -> bool {
        self.smtp_send_waits.contains(&account)
    }

    /// Whether `account` is a personal Microsoft account kept in step through Graph: the one page
    /// for its older sign-in asks to send over SMTP too.
    pub(crate) fn smtp_on_page(&self, account: Id) -> bool {
        self.session.mailbox.account(account).is_some_and(mailcraft_engine::cmd::graph_send::sends_by_smtp)
    }

    /// The owner answered the one page for `account`: when it gave sending over SMTP (`given`), the
    /// mail that waited goes now (or when the run under way has ended). When it didn't, the mail
    /// waits, and what the status line says is returned.
    pub(crate) fn smtp_send_answered(&mut self, account: Id, given: bool) -> Option<String> {
        if !self.smtp_send_waits.contains(&account) {
            return None;
        }
        if !given {
            // (Not put again by itself at every Send/Receive: File › Info has Ask again.)
            self.sync_declined.insert(account);
            return Some(tl!("Microsoft didn't allow MailCraft to send this account's mail: it waits in the Outbox").to_string());
        }
        self.smtp_send_waits.remove(&account);
        if self.sync_rx.is_some() || self.graph_rx.is_some() {
            // (In line, as an account waiting its turn is: it starts when the other has ended.)
            let queue = &mut self.session.driver.round.queue;
            if !queue.iter().any(|(queued, _)| *queued == account) {
                queue.push_back((account, false));
            }
            return None;
        }
        self.start_sync(&json!({"account": account})).err()
    }

    /// Sending's part of File › Info's line about keeping in step with Outlook: `None` while
    /// nothing waits for it.
    pub(crate) fn smtp_sync_part(&self, account: Id) -> Option<(String, bool, Perm)> {
        if !self.smtp_send_waiting(account) {
            return None;
        }
        if self.sync_asking.contains(&account) {
            return Some((tl!("Sending mail: asking for your permission…").to_string(), false, Perm::Asking));
        }
        Some((tl!("Sending mail: waiting for your permission").to_string(), true, Perm::Waits))
    }
}

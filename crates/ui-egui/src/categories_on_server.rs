// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whether the categories the owner gives the mail of an IMAP account are kept on its mail server
//! (#3355): asked once for each account, when the first of them waits for the answer, and changed in
//! Account Settings. Until a yes, and after a no, they stay on this computer.
//!
//! The answer is the owner's own click alone, as for the mailbox's encryption
//! ([`crate::mailbox_encryption`]): `ui.categoriesOnServer` is refused for the control channel, a
//! script and an agent, input the control channel injected answers nothing, and no command of the
//! engine gives the answer. A question that goes away unanswered is put again at the next start, and
//! one whose account got another server or sign-in name while it was open is put again at once.

use mailcraft_engine::cmd::account::answer_categories;
use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::MailApp;
use crate::dialogs::{Dialog, Question};
use crate::mailbox_encryption::by_owner;

pub(crate) const COMMAND: &str = "ui.categoriesOnServer";

/// The question, for the account at `address`.
fn question(address: &str) -> Question {
    Question {
        more: vec![(tl!("Keep on This Computer").to_string(), json!({"value": false}))],
        cancel: Some(tl!("Not Now").to_string()),
        ..Question::new(
            tl!("Keep Categories on the Mail Server?"),
            crate::i18n::fmt(
                tl!(
                    "Categories you give mail of {address} can be kept on its mail server, those you gave before too. They then show on your other computers, and to anyone else who opens this mailbox."
                ),
                &[("address", address)],
            ),
            tl!("Keep on Server"),
            json!({"value": true}),
        )
    }
}

impl MailApp {
    /// Each frame: put the question when a category waits for its answer. (Looked for once after
    /// each change, not in each frame.)
    pub(crate) fn categories_question_tick(&mut self) {
        // (A mailbox whose servers aren't confirmed yet reaches none, and is asked nothing about them.)
        if self.services.sync.is_none() || self.unconfirmed || !self.ask_window().is_free() {
            return;
        }
        let now = (self.session.openings(), self.session.rev());
        if self.categories_looked == Some(now) {
            return;
        }
        match self.session.categories_question(&self.ask_window(), &self.categories_put_off) {
            Some(account) => {
                self.ask_categories(account);
            }
            None => self.categories_looked = Some(now),
        }
    }

    /// Put the question for `account`; not again by itself in this run.
    fn ask_categories(&mut self, account: Id) -> bool {
        let Some(a) = self.session.mailbox.account(account) else { return false };
        let ask = question(&mailcraft_names::shown(&a.email, 254));
        let params = json!({"account": account, "server": a.sign_in_server(false)});
        self.categories_put_off.insert(account);
        self.set_dialog(Some(Dialog::Confirm { command: COMMAND.to_string(), params, ask: Box::new(ask) }));
        true
    }

    /// The question for `account` is still to be answered.
    fn ask_categories_again(&mut self, account: Id) {
        self.categories_put_off.remove(&account);
        self.categories_looked = None;
    }

    /// The owner's answer for `account`, from the question or Account Settings. Nobody else's.
    pub(crate) fn answer_categories(&mut self, account: Id, keep: bool) -> Result<(), String> {
        if !by_owner(self) {
            self.ask_categories_again(account);
            return Err(tl!("Only you can choose where categories are kept: it is never done for a script or an agent").to_string());
        }
        answer_categories(&mut self.session, account, keep).map_err(|e| e.to_string())?;
        self.note_categories_answers();
        Ok(())
    }

    /// For a stand-in host (the screenshot example): the question for the first account, as an IMAP
    /// one, or (`settings`) its Account Settings.
    #[doc(hidden)]
    pub fn stand_in_categories_question(&mut self, settings: bool) {
        let Some(a) = self.session.mailbox.accounts.iter_mut().find(|a| !a.is_shared()) else {
            return;
        };
        let id = a.id;
        a.kind = mailcraft_model::AccountKind::Imap;
        a.incoming.get_or_insert_with(|| mailcraft_model::Server { host: "imap.example.org".into(), port: 993, ..Default::default() });
        if settings {
            a.answer_categories(true);
            let _ = self.run("account.add", json!({"id": id}));
        } else {
            self.ask_categories(id);
        }
    }
}

/// `ui.categoriesOnServer`: the answer. (The question puts it.)
pub(crate) fn ui_command(app: &mut MailApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id != COMMAND {
        return None;
    }
    let Some(account) = p.get("account").and_then(Value::as_u64) else { return Some(Err(tl!("`account` is required").to_string())) };
    let Some(keep) = p.get("value").and_then(Value::as_bool) else { return Some(Err(tl!("`value` is true or false").to_string())) };
    // The answer is about the server the question was about, and no other.
    let server = app.session.mailbox.account(account).map(|a| a.sign_in_server(false));
    if by_owner(app) && server.as_deref() != p.get("server").and_then(Value::as_str) {
        app.ask_categories_again(account);
        return Some(Ok(json!({"pending": COMMAND})));
    }
    Some(app.answer_categories(account, keep).map(|()| json!({"account": account, "value": keep})))
}

#[cfg(test)]
#[path = "categories_on_server_tests.rs"]
mod tests;

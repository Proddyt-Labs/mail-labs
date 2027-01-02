// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Switching a Microsoft account kept in step by IMAP over to Microsoft Graph (R3.7): the page
//! that offers it, once for each such account, and what the window does after the owner's answer.
//!
//! The engine does the switch (`account.graphSwitch`); the window only sees to it that it gets
//! its chance:
//!
//! - **The page** opens by itself (where the host wants it offered: `offer_graph_switch`) for each account still on IMAP that its owner wasn't asked
//!   about yet, when nothing else is on screen. Switch and Later each answer it for good; closing
//!   it without either asks again the next time MailCraft starts. It opens any time from command
//!   search ("Switch to Microsoft Graph", `ui.graphSwitch`).
//! - **Switch** (`ui.switchToGraph`): when something waits for the IMAP server, a Send/Receive of
//!   the account goes first, and the switch happens once nothing waits any more (checked again
//!   after every Send/Receive of the account, so a switch that waits while offline goes ahead
//!   by itself once a run gets through). Then the account's first Send/Receive through Graph
//!   starts, and the status bar says where the copy of the mailbox from before is.
//! - **The copy first, off the window's thread.** Where the host can write files in the
//!   background (`Services::write_copy`), the copy of the mailbox is written there while the page
//!   says so with a spinner, and the engine's switch runs once it is on disk; a copy that can't be
//!   written changes nothing, and the account stays on IMAP. When the mailbox changed while it was
//!   written, it is written again, [`MAX_COPIES`] times in all; then the account stays on IMAP too.
//!   Elsewhere `account.graphSwitch` writes it itself.
//! - **Never under a run.** What a run still brings is of the account as it was when it began, so
//!   nothing switches while one is under way (#3335): Switch is noted and goes on when it has ended,
//!   Switch without Them and the command itself are refused. And no Send/Receive starts while the
//!   copy is written, which it would put out of date.

use egui::vec2;
use mailcraft_i18n::Text;
use mailcraft_model::{GraphSwitch, Id};
use serde_json::{Value, json};

use crate::MailApp;
use crate::dialogs::{Dialog, button_row, window};
use crate::i18n::fmt;
use crate::theme::semibold;
use crate::widgets::primary_button;

/// How many copies in a row are written for a switch while the mailbox changes under each.
const MAX_COPIES: u8 = 3;

/// Why nothing switched after that many.
const KEPT_CHANGING: &str =
    tl_later!("your mailbox kept changing while the copy was being saved, so the account stays on IMAP. Try again at a quieter time");

/// Why no second switch starts.
pub(crate) const BEING_SAVED: &str = tl_later!("A copy of the mailbox is being saved for a switch already: wait for it to finish.");

/// Why an answer that can't wait by itself isn't carried out under a run.
const UNDER_A_RUN: &str = tl_later!("Send/Receive or a sign-in is under way: wait for it to end, or stop it, then switch to Microsoft Graph again.");

/// Why no Send/Receive starts while the copy is written.
pub(crate) const COPY_FIRST: &str =
    tl_later!("A copy of your mailbox is being saved before the switch to Microsoft Graph. Send/Receive can start once it is saved.");

/// The copy of the mailbox being written before `account` switches (`answer`), at `path`.
pub(crate) struct Copying {
    account: Id,
    answer: String,
    path: std::path::PathBuf,
    /// The mailbox opening the copy was written for ([`mailcraft_engine::Session::openings`]).
    opening: u64,
    /// The mailbox's revision it is a copy of ([`mailcraft_engine::Session::rev`]).
    rev: u64,
    rx: std::sync::mpsc::Receiver<Result<(), Text>>,
}

/// The account's address, as the page and the status bar name it.
fn address(app: &MailApp, account: Id) -> String {
    app.session.mailbox.account(account).map(|a| if a.email.trim().is_empty() { a.shown_name(200) } else { a.email.clone() }).unwrap_or_default()
}

/// What the page says, paragraph by paragraph (the list's items begin with a bullet).
pub(crate) fn wording(account: &str) -> Vec<String> {
    let with = |text: &str| fmt(text, &[("account", account)]);
    vec![
        with(tl!(
            "MailCraft can now keep {account} in step with Microsoft through Microsoft Graph, the way Outlook on the web does, instead of IMAP. Your folders, flags, categories and drafts then match what you see in Outlook, and your mail keeps coming even where your organisation has turned IMAP off."
        )),
        tl!("When you switch:").to_string(),
        format!(
            "•  {}",
            tl!(
                "Anything still waiting to go to the server goes first: mail in the Outbox, and flags and moves made while you were offline. If MailCraft can't reach the server, the switch waits until it can."
            )
        ),
        format!("•  {}", tl!("Before anything changes, a copy of your whole mailbox is saved next to it, with today's date in its name.")),
        format!(
            "•  {}",
            tl!(
                "The mail of this account is then downloaded again from Microsoft. The newest messages show within minutes; the rest follows in the background."
            )
        ),
        format!(
            "•  {}",
            with(tl!(
                "Drafts you haven't sent go to your Drafts on the server. Folders and messages that are only on this computer stay on this computer, in a folder called \"Kept from {account}\". Your folders in Favorites stay there."
            ))
        ),
        format!("•  {}", tl!("You may be asked to sign in with Microsoft again, to let MailCraft read and change your mail there.")),
        tl!("Later keeps this account on IMAP for now. You can switch whenever you like: search the commands for \"Switch to Microsoft Graph\".")
            .to_string(),
    ]
}

/// What the page says to an owner whose switch waits because the IMAP server can't be reached
/// with what waits for it: `n` changes would be left behind.
pub(crate) fn waiting_wording(account: &str, n: usize) -> Vec<String> {
    let left = if n == 0 {
        tl!("No changes are left behind: only mail in the Outbox is waiting.").to_string()
    } else {
        tln!(
            n,
            "{n} change waiting for the IMAP server won't reach it; it stays in the backup copy.",
            "{n} changes waiting for the IMAP server won't reach it; they stay in the backup copy."
        )
    };
    vec![
        fmt(tl!("{account} is switching to Microsoft Graph, but MailCraft can't reach its IMAP server to send what is waiting there first."), &[("account", account)]),
        tl!("Keep waiting, and the switch goes ahead by itself once MailCraft can reach the server. Or switch without them, if the server can't be reached any more (for example, your organisation has turned IMAP off):").to_string(),
        left,
        tl!("A copy of your whole mailbox is saved next to it first, as always. Mail in the Outbox isn't left behind: it is sent through Microsoft Graph.").to_string(),
    ]
}

/// Whether `account`'s switch is waiting for its IMAP server.
fn switch_waits(app: &MailApp, account: Id) -> bool {
    app.session.mailbox.account(account).is_some_and(|a| a.on_imap_with_microsoft() && a.graph_switch == GraphSwitch::Switching)
}

/// Draw the page for `account`. `true` when it is done with (answered, or closed).
pub(crate) fn show(app: &mut MailApp, ctx: &egui::Context, account: Id) -> bool {
    if copying(app, account) {
        return show_copying(app, ctx, account);
    }
    if switch_waits(app, account) {
        return show_waiting(app, ctx, account);
    }
    let whose = address(app, account);
    let (mut answer, mut places): (Option<&str>, _) = (None, Vec::new());
    let ready = crate::agent_gate::question_ready(app, ctx, crate::keys::dialog_layer());
    let open = window(ctx, tl!("Switch to Microsoft Graph"), 520.0, |ui| {
        let lines = wording(&whose);
        for line in &lines {
            if line == tl!("When you switch:") {
                ui.label(egui::RichText::new(line.as_str()).font(semibold(13.0)));
            } else if let Some(item) = line.strip_prefix("•  ") {
                // An item of the list, its lines under its first word.
                ui.horizontal_top(|ui| {
                    ui.label("•");
                    ui.add(egui::Label::new(item).wrap());
                });
            } else {
                ui.add(egui::Label::new(line.as_str()).wrap());
            }
        }
        ui.add_space(6.0);
        button_row(ui, |ui| {
            // Neither Enter nor Escape answers it: each answer takes a deliberate click.
            let switch = primary_button(ui, tl!("Switch"), ready);
            places.push(switch.rect);
            // (Named for screen readers: the button paints its own words.)
            switch.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ready, tl!("Switch")));
            if switch.clicked() {
                answer = Some("switch");
            }
            if ui.add(egui::Button::new(tl!("Later")).min_size(vec2(72.0, 26.0))).clicked() {
                answer = Some("later");
            }
        });
    });
    if !crate::agent_gate::question_stood(app, places) {
        answer = answer.filter(|a| *a != "switch");
    }
    if let Some(answer) = answer {
        app.answer_by_hand(account, answer);
        // While the copy is written, the page stays to say so.
        return !copying(app, account);
    }
    !open
}

fn copying(app: &MailApp, account: Id) -> bool {
    app.graph_switch_copy.as_ref().is_some_and(|c| c.account == account && c.answer != "later")
}

/// The page while the copy of the mailbox is written: a spinner, and what is happening. Closing
/// it doesn't stop anything; the status bar says when the switch is made.
fn show_copying(app: &mut MailApp, ctx: &egui::Context, account: Id) -> bool {
    let whose = address(app, account);
    let open = window(ctx, tl!("Switch to Microsoft Graph"), 520.0, |ui| {
        ui.horizontal(|ui| {
            crate::software::spinner(ui, 18.0, None);
            ui.add_space(6.0);
            ui.label(egui::RichText::new(tl!("Saving a copy of your mailbox before the switch…")).font(semibold(13.0)));
        });
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(fmt(
                tl!("A large mailbox takes a while. {account} switches to Microsoft Graph as soon as the copy is saved; nothing has changed yet."),
                &[("account", &whose)],
            ))
            .wrap(),
        );
    });
    // The spinner turns while the copy is written.
    crate::software::repaint_after(ctx, std::time::Duration::from_millis(100));
    !open || !copying(app, account)
}

/// The page for a switch that waits: Keep Waiting, or Switch without Them. With nothing waiting for
/// the server it only waits for a run to end, and there is nothing to switch without.
fn show_waiting(app: &mut MailApp, ctx: &egui::Context, account: Id) -> bool {
    let whose = address(app, account);
    let n = mailcraft_engine::cmd::graph_switch::left_behind(&app.session, account);
    let for_the_server = mailcraft_engine::cmd::graph_switch::waiting(&app.session, account) > 0;
    let lines = if for_the_server { waiting_wording(&whose, n) } else { vec![after_the_run(&whose)] };
    let (mut answer, mut places): (Option<&str>, _) = (None, Vec::new());
    let ready = crate::agent_gate::question_ready(app, ctx, crate::keys::dialog_layer());
    let open = window(ctx, tl!("Switch to Microsoft Graph"), 520.0, |ui| {
        for line in &lines {
            ui.add(egui::Label::new(line.as_str()).wrap());
        }
        ui.add_space(6.0);
        button_row(ui, |ui| {
            // Waiting is what loses nothing: it is the button that stands out.
            let wait = primary_button(ui, tl!("Keep Waiting"), true);
            wait.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Keep Waiting")));
            if wait.clicked() {
                answer = Some("wait");
            }
            let without = for_the_server.then(|| ui.add_enabled(ready, egui::Button::new(tl!("Switch without Them")).min_size(vec2(72.0, 26.0))));
            places = std::iter::once(wait.rect).chain(without.iter().map(|b| b.rect)).collect();
            if without.is_some_and(|b| b.clicked()) {
                answer = Some("switchWithout");
            }
        });
    });
    if !crate::agent_gate::question_stood(app, places) {
        answer = answer.filter(|a| *a != "switchWithout");
    }
    match answer {
        Some("switchWithout") => {
            app.answer_by_hand(account, "switchWithout");
            !copying(app, account)
        }
        Some(_) => true,
        None => !open,
    }
}

/// The account the switch's commands are about when none is named.
fn first_on_imap(mb: &mailcraft_model::Mailbox) -> Option<Id> {
    mb.accounts.iter().find(|a| a.on_imap_with_microsoft()).map(|a| a.id)
}

/// What is said of a switch that waits for the end of a run alone.
fn after_the_run(whose: &str) -> String {
    fmt(tl!("{account} switches to Microsoft Graph as soon as the Send/Receive or sign-in under way has ended."), &[("account", whose)])
}

/// Why `account.graphSwitch`, run as it is (`params`), isn't carried out now: a run is under way, or
/// the window is writing the copy for a switch of its own. Later calls that switch off: what is
/// written is waited for, and nothing is done with it.
pub(crate) fn refused(app: &mut MailApp, params: &Value) -> Option<String> {
    let later = params.get("answer").and_then(Value::as_str).is_some_and(|a| a.trim().eq_ignore_ascii_case("later"));
    let account = mailcraft_engine::p::id(params, "account").or_else(|| first_on_imap(&app.session.mailbox));
    if later {
        if let Some(c) = app.graph_switch_copy.as_mut().filter(|c| Some(c.account) == account) {
            c.answer = "later".into();
            if matches!(app.dialog, Some(Dialog::GraphSwitch { account }) if account == c.account) {
                app.set_dialog(None);
            }
        }
        return None;
    }
    let why = match () {
        () if app.graph_switch_copy.is_some() => Some(tl!(BEING_SAVED).to_string()),
        () if app.syncing() || app.graph_running() => Some(tl!(UNDER_A_RUN).to_string()),
        () => None,
    };
    if why.is_none()
        && let Some(account) = account
    {
        called(app, account);
    }
    why
}

/// A command asks for the switch of `account`: it is told itself when that fails, without a message
/// box. (A switch already under way is somebody else's.)
fn called(app: &mut MailApp, account: Id) {
    if app.graph_switch_copy.is_none() && !switch_waits(app, account) {
        app.graph_switch_quiet.insert(account);
    }
}

impl MailApp {
    /// The owner pressed a button of the page.
    fn answer_by_hand(&mut self, account: Id, answer: &str) {
        self.graph_switch_quiet.remove(&account);
        if let Err(e) = self.switch_to_graph(account, answer) {
            self.switch_failed(account, e);
        }
    }

    /// `account`'s switch failed, and `said` tells why, and often what to do about it: in the status
    /// bar, which cuts it and lets it go in seconds, and in a message box that stays
    /// ([`MailApp::graph_switch_box`]), one until the owner asks for the switch again.
    fn switch_failed(&mut self, account: Id, said: String) {
        if self.graph_switch_quiet.insert(account) {
            // (As the status bar has it: a file by its name alone.)
            self.graph_switch_failures.push(crate::file_names::names_only(&said));
        }
        self.status(said);
    }

    /// Once a frame is laid out: the message box that says why a switch failed, when one is owed,
    /// nothing else is asking the owner anything and nothing is being typed.
    pub(crate) fn graph_switch_box(&mut self, ctx: &egui::Context) {
        if self.graph_switch_failures.is_empty() || self.dialog.is_some() || ctx.text_edit_focused() {
            return;
        }
        let text = self.graph_switch_failures.remove(0);
        self.set_dialog(Some(Dialog::Refused { text }));
    }

    fn graph_switch_busy(&self) -> bool {
        self.syncing()
            || self.graph_running()
            || self.signing_in.is_some()
            || self.approving()
            || self.graph_switch_copy.is_some()
            // (Its form is being changed, or about to be: the copy would be in the one it leaves.)
            || !self.mailbox_encryption.inspect().is_null()
    }

    /// Each frame: the copy of the mailbox written before a switch is done (the switch is made, or,
    /// when the mailbox changed meanwhile, the copy again) or couldn't be written (nothing changes,
    /// and the status bar says why).
    pub(crate) fn poll_graph_switch_copy(&mut self) {
        let Some(c) = &self.graph_switch_copy else { return };
        // (None starts while it is written. One that did all the same ends first, and what it
        // brought is then seen as a change.)
        if self.syncing() || self.graph_running() {
            return;
        }
        let done = match c.rx.try_recv() {
            Ok(done) => done,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(mailcraft_engine::cmd::graph_switch::copy_stopped()),
        };
        let Some(c) = self.graph_switch_copy.take() else { return };
        // A copy of another mailbox, which was replaced while it was written: nothing switches.
        if c.opening != self.session.openings() {
            self.session.graph_switch_backup = None;
            return;
        }
        // Later was said meanwhile. (The next switch writes its copy over this one.)
        if c.answer == "later" {
            self.graph_switch_outdated.insert(c.account, (c.path, 0));
            return;
        }
        // The page that said the copy was being saved has said all it had to.
        let page = |app: &MailApp| matches!(app.dialog, Some(Dialog::GraphSwitch { account }) if account == c.account);
        let shown = page(self);
        if shown {
            self.set_dialog(None);
        }
        let whose = address(self, c.account);
        let done = match done {
            // What changed since isn't in it, and the switch would drop it: once more.
            Ok(()) if c.rev != self.session.rev() => {
                let copies = self.graph_switch_outdated.get(&c.account).map_or(1, |(_, n)| n.saturating_add(1));
                self.graph_switch_outdated.insert(c.account, (c.path.clone(), copies));
                if copies < MAX_COPIES {
                    if let Err(e) = self.switch_to_graph(c.account, &c.answer) {
                        self.switch_failed(c.account, e);
                    }
                    // (A page its owner closed stays closed.)
                    if !shown && page(self) {
                        self.set_dialog(None);
                    }
                    return;
                }
                Err(Text::new(KEPT_CHANGING, Vec::new()))
            }
            done => done,
        };
        match done {
            Ok(()) => {
                self.graph_switch_outdated.remove(&c.account);
                self.session.graph_switch_backup = Some((c.account, c.path));
                if let Err(e) = self.switch_now(c.account, &c.answer) {
                    self.switch_failed(c.account, e);
                }
                self.session.graph_switch_backup = None;
            }
            Err(e) => {
                // (A reason of ours without its values: one is a message's subject.)
                let logged = if e.is_verbatim() { e.to_string() } else { e.template.to_string() };
                log::warn!("the copy of the mailbox before the switch to Microsoft Graph couldn't be written: {logged}");
                mailcraft_engine::cmd::graph_switch::call_off(&mut self.session, c.account);
                // (Asked again the next time the program runs, or when the owner likes.)
                self.graph_switch_shown.insert(c.account);
                if let Some((_, copies)) = self.graph_switch_outdated.get_mut(&c.account) {
                    *copies = 0;
                }
                // (What the system said names the file it was about, never the folders it is in.)
                let e = if e.is_verbatim() { Text::verbatim(crate::file_names::names_only(&e.to_string())) } else { e };
                let why = mailcraft_engine::cmd::graph_switch::copy_failed(e).in_lang(crate::i18n::current());
                self.switch_failed(c.account, fmt(tl!("{account} couldn't switch to Microsoft Graph: {why}"), &[("account", &whose), ("why", &why)]));
            }
        }
    }

    /// Another mailbox took the place of the open one: a switch to Graph that was under way for
    /// the old one, its copy and its backup, belong to it alone.
    pub(crate) fn forget_graph_switch(&mut self) {
        self.graph_switch_copy = None;
        self.graph_switch_outdated.clear();
        self.session.graph_switch_backup = None;
        self.graph_switch_shown.clear();
        self.graph_switch_tried.clear();
        self.graph_switch_waiting_shown.clear();
        self.graph_switch_failures.clear();
        self.graph_switch_quiet.clear();
        if matches!(self.dialog, Some(Dialog::GraphSwitch { .. })) {
            self.set_dialog(None);
        }
    }

    /// Each frame, when nothing else is on screen: a switch that waits goes ahead once nothing
    /// waits for the IMAP server any more, and an account its owner wasn't asked about gets the
    /// page.
    pub(crate) fn tick_graph_switch(&mut self) {
        // (A mailbox from a file waits for its servers to be confirmed, and for a word on the changes
        // that came with it: nothing starts by itself.)
        if self.dialog.is_some() || self.needs_setup() || self.unconfirmed || self.session.mailbox.from_file.mail || self.graph_switch_busy() {
            return;
        }
        let accounts: Vec<(Id, GraphSwitch)> =
            self.session.mailbox.accounts.iter().filter(|a| a.on_imap_with_microsoft()).map(|a| (a.id, a.graph_switch)).collect();
        for (account, state) in &accounts {
            if *state == GraphSwitch::Switching
                && !self.graph_switch_tried.contains(account)
                && mailcraft_engine::cmd::graph_switch::waiting(&self.session, *account) == 0
            {
                // Once until the next Send/Receive of the account: a switch that can't be made
                // (the mailbox isn't in a file) isn't tried every frame.
                self.graph_switch_tried.insert(*account);
                if let Err(e) = self.switch_to_graph(*account, "switch") {
                    self.switch_failed(*account, e);
                }
                return;
            }
        }
        if !self.offer_graph_switch {
            return;
        }
        let asked = accounts.iter().find(|(account, state)| *state == GraphSwitch::NotAsked && !self.graph_switch_shown.contains(account));
        if let Some((account, _)) = asked {
            self.graph_switch_shown.insert(*account);
            self.set_dialog(Some(Dialog::GraphSwitch { account: *account }));
        }
    }

    /// A Send/Receive of `account` by IMAP is over: a switch that waits for it looks again. Where
    /// the run `failed` (stopped or called off is no failure) and something still waits for the
    /// server, the owner is told, and offered to switch without it.
    pub(crate) fn graph_switch_after_sync(&mut self, account: Id, failed: bool) {
        let switching = self.session.mailbox.account(account).is_some_and(|a| a.on_imap_with_microsoft() && a.graph_switch == GraphSwitch::Switching);
        if !switching {
            return;
        }
        self.graph_switch_tried.remove(&account);
        if failed && mailcraft_engine::cmd::graph_switch::waiting(&self.session, account) > 0 {
            let whose = address(self, account);
            self.status(fmt(tl!("The switch of {account} to Microsoft Graph waits until MailCraft can reach the server."), &[("account", &whose)]));
            // Once a run of the program, the owner is offered to switch without what waits.
            if self.offer_graph_switch && self.dialog.is_none() && self.graph_switch_waiting_shown.insert(account) {
                self.set_dialog(Some(Dialog::GraphSwitch { account }));
            }
        }
    }

    /// The owner's answer for `account`: `switch`, `switchWithout` or `later`. Where the switch
    /// would be made now and the host can write files in the background, the copy of the mailbox
    /// is written there first ([`MailApp::poll_graph_switch_copy`] makes the switch after it).
    pub(crate) fn switch_to_graph(&mut self, account: Id, answer: &str) -> Result<Value, String> {
        if answer != "later" && self.graph_switch_copy.is_some() {
            return Err(tl!(BEING_SAVED).to_string());
        }
        if answer != "later" && self.graph_switch_busy() {
            return self.switch_after_the_run(account, answer);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if answer != "later" {
            let now = answer == "switchWithout" || mailcraft_engine::cmd::graph_switch::waiting(&self.session, account) == 0;
            let on_imap = self.session.mailbox.account(account).is_some_and(|a| a.on_imap_with_microsoft());
            if now
                && on_imap
                && let Some(write) = &self.services.write_copy
            {
                let whose = address(self, account);
                let (path, copy) = mailcraft_engine::cmd::graph_switch::prepare_backup(&self.session, account).map_err(|e| {
                    fmt(
                        tl!("{account} couldn't switch to Microsoft Graph: {why}"),
                        &[("account", &whose), ("why", &e.in_lang(crate::i18n::current()))],
                    )
                })?;
                // (Over the one the mailbox changed under, when that is beside it too.)
                let outdated = self.graph_switch_outdated.get(&account).map(|(old, _)| old).filter(|old| old.parent() == path.parent());
                let path = outdated.cloned().unwrap_or(path);
                let rx = write(self.session.path.clone().unwrap_or_default(), path.clone(), copy);
                let (opening, rev) = (self.session.openings(), self.session.rev());
                self.graph_switch_copy = Some(Copying { account, answer: answer.to_string(), path, opening, rev, rx });
                if self.dialog.is_none() {
                    self.set_dialog(Some(Dialog::GraphSwitch { account }));
                }
                self.status(tl!("Saving a copy of your mailbox before the switch…"));
                return Ok(json!({"account": account, "saving": true}));
            }
        }
        self.switch_now(account, answer)
    }

    /// The owner's answer for `account` while a run or a sign-in is under way: Switch is noted, and
    /// [`MailApp::tick_graph_switch`] goes on with it once that has ended; Switch without Them isn't
    /// noted anywhere, so it is refused.
    fn switch_after_the_run(&mut self, account: Id, answer: &str) -> Result<Value, String> {
        if answer == "switchWithout" {
            // (Offered again after the account's next run that doesn't reach the server.)
            self.graph_switch_waiting_shown.remove(&account);
            return Err(tl!(UNDER_A_RUN).to_string());
        }
        mailcraft_engine::cmd::graph_switch::note_switching(&mut self.session, account);
        self.graph_switch_tried.remove(&account);
        let waiting = mailcraft_engine::cmd::graph_switch::waiting(&self.session, account);
        if waiting > 0 {
            self.session.driver.round.put_back(account, false);
        }
        self.status(after_the_run(&address(self, account)));
        Ok(json!({"account": account, "switched": false, "waiting": waiting}))
    }

    /// The engine's switch for `account`, as the owner answered.
    fn switch_now(&mut self, account: Id, answer: &str) -> Result<Value, String> {
        let whose = address(self, account);
        let quiet = self.graph_switch_quiet.contains(&account);
        let said = self.execute("account.graphSwitch", json!({"account": account, "answer": answer}));
        // (The command is the window's own here, nobody's who called it.)
        if !quiet {
            self.graph_switch_quiet.remove(&account);
        }
        let said = said.map_err(|e| {
            let why = self.refusal_said(&e);
            fmt(tl!("{account} couldn't switch to Microsoft Graph: {why}"), &[("account", &whose), ("why", &why)])
        })?;
        if said.get("later").and_then(Value::as_bool) == Some(true) {
            self.status(fmt(
                tl!("{account} stays on IMAP for now. To switch later, search the commands for \"Switch to Microsoft Graph\"."),
                &[("account", &whose)],
            ));
            return Ok(said);
        }
        if said.get("switched").and_then(Value::as_bool) != Some(true) {
            // Something waits for the IMAP server: a Send/Receive first, and the switch after it.
            if !self.graph_switch_busy() {
                self.start_sync(&json!({"account": account}))?;
            }
            self.status(fmt(
                tl!("Sending what is waiting for the server first; then {account} switches to Microsoft Graph."),
                &[("account", &whose)],
            ));
            return Ok(said);
        }
        let backup = said.get("backup").and_then(Value::as_str).unwrap_or_default().to_string();
        let left = said.get("leftBehind").and_then(Value::as_u64).unwrap_or(0);
        // The account's first run through Graph: its folders, then its mail, afresh.
        let started = self.start_sync(&json!({"account": account}));
        self.status(fmt(
            tl!(
                "{account} now uses Microsoft Graph, and its mail is downloading again. A copy of your mailbox from before the switch is in {backup}."
            ),
            &[("account", &whose), ("backup", &backup)],
        ));
        if answer == "switchWithout" && left > 0 {
            let said = tln!(
                left,
                "{account} now uses Microsoft Graph, and its mail is downloading again. {n} change that didn't reach the IMAP server is in the copy of your mailbox from before the switch: {backup}.",
                "{account} now uses Microsoft Graph, and its mail is downloading again. {n} changes that didn't reach the IMAP server are in the copy of your mailbox from before the switch: {backup}."
            );
            self.status(fmt(&said, &[("account", &whose), ("backup", &backup)]));
        }
        if let Err(e) = started {
            log::warn!("the first Send/Receive after the switch didn't start: {e}");
        }
        Ok(said)
    }
}

/// The window's commands of the switch.
pub(crate) fn ui_command(app: &mut MailApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if !matches!(id, "ui.graphSwitch" | "ui.switchToGraph") {
        return None;
    }
    let mb = &app.session.mailbox;
    let account = mailcraft_engine::p::u64(p, "account")
        .or_else(|| first_on_imap(mb))
        .filter(|id| mb.account(*id).is_some_and(|a| a.on_imap_with_microsoft()))
        .ok_or_else(|| tl!("No Microsoft account is kept in step by IMAP").to_string());
    Some(match id {
        "ui.graphSwitch" => {
            account.and_then(|account| app.ask_in(Some(Dialog::GraphSwitch { account }), "graphSwitch").map(|_| json!({"account": account})))
        }
        "ui.switchToGraph" => match (account, p.get("answer").and_then(Value::as_str)) {
            (Ok(account), Some(answer @ ("switch" | "switchWithout" | "later"))) => {
                called(app, account);
                app.switch_to_graph(account, answer)
            }
            (Ok(_), _) => Err("`answer` is switch, switchWithout or later".to_string()),
            (Err(e), _) => Err(e),
        },
        _ => return None,
    })
}

#[cfg(test)]
#[path = "graph_switch_tests.rs"]
pub(crate) mod tests;

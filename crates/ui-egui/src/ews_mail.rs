// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Exchange server account kept in step through Exchange Web Services (#252, E6), in the
//! window: its Send/Receive, and the password it goes with. Its messages are fetched whole as a
//! Microsoft account's are ([`crate::graph_fetch`]).
//!
//! The engine says what a run reads (`sync.ewsRequest`) and takes in what it brings
//! ([`apply_ews_mail`]); the host does the talking in between ([`crate::Services::ews`]) and hands
//! the run back in pieces, the folder list first, then a page of a folder at a time. A run goes in
//! the place of an IMAP one ([`MailRun`]), so that it waits its turn in a round, Cancel stops it,
//! Skip and Send/Receive Progress know it, and a round that starts by itself every few minutes
//! takes it along.
//!
//! **The password** is what the owner types when the first run asks for it. It is kept in memory
//! until the app closes (`MailApp::passwords`), never in the mailbox file, a log or a command's
//! params, and goes to the server the account names now: a change of that address forgets it
//! ([`MailApp::secret_key`]). It is remembered with the operating system, when the owner lets it
//! be, by the Add Account page and by a run as soon as the server has answered it with its
//! folders or its mail (#802). A password the server turns down (a 401) is forgotten, so that the
//! next Send/Receive asks again rather than send it once more; a round by itself leaves the
//! account out until the owner asks for its Send/Receive. The window asks for it again at once
//! when the run was the owner's (the first one after Add Account among them), and the status bar
//! offers Sign In Again until a password is typed (#971).
//!
//! **A certificate** the system doesn't trust, or one that is not the one trusted for the account,
//! stops the run at its first request, before the password goes: the account says it needs the
//! certificate question (`EwsMailResult::untrusted`) and nothing is repeated by itself.
//!
//! **Work started for one mailbox stays with it**: a run under way when another mailbox takes its
//! place is called off, and nothing it still brings is taken in.
//!
//! **Going up**: what was changed here, saved as a draft or queued in the Outbox goes with the next run, which
//! takes it up before it reads; something made while a run is under way calls it off to go up first.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Mutex};

use mailcraft_engine::cmd::ews_mail::apply_ews_mail;
use mailcraft_model::Id;
use mailcraft_model::sync::{EwsFetchRequest, EwsMailRequest, EwsMailResult, EwsScope, SyncPhase};
use serde_json::{Value, json};

use crate::graph_fetch::SignedInWith;
use crate::{MailApp, MailRun, dialogs};

/// What the host is asked to run ([`crate::Services::ews`]).
pub struct EwsJob {
    pub request: EwsMailRequest,
    /// The account's password, with the request's user name (or the account's address) the
    /// credential of a Basic sign-in over TLS. Never logged.
    pub secret: mailcraft_model::secret::Secret,
    /// Set when the owner stops the run (Cancel): it stops before its next request.
    pub cancel: Arc<AtomicBool>,
    /// The server id of the mail folder on screen now (empty for none), kept up to date by the
    /// window while the run is under way: a run of every folder reads it next
    /// ([`mailcraft_ews::sync_mail_following`]). Never logged.
    pub on_screen: Arc<Mutex<String>>,
}

impl EwsJob {
    /// What [`EwsJob::on_screen`] says now; `None` when it says nothing.
    pub fn folder_on_screen(&self) -> Option<String> {
        on_screen_now(&self.on_screen)
    }
}

/// What `shared` says is on screen now; `None` for nothing (or a lock a panicking thread left).
pub fn on_screen_now(shared: &Mutex<String>) -> Option<String> {
    shared.lock().ok().map(|id| id.clone()).filter(|id| !id.is_empty())
}

/// Whether `piece` says what became of something its run took up: changes of folders or of
/// messages, drafts, messages sent, copies cleared, or (the host's own piece before the run)
/// messages held back because they couldn't be signed. Taking it in may lower what waits to go,
/// and that is the run's own doing, not the owner's. (Only these: what waits to go is counted over
/// the whole account, too much to count again for every page read.)
pub(crate) fn says_what_went_up(piece: &EwsMailResult) -> bool {
    !(piece.changes.is_empty()
        && piece.messages.is_empty()
        && piece.drafts.is_empty()
        && piece.sent.is_empty()
        && piece.unsigned.is_empty()
        && piece.cleared.is_empty())
}

/// What the host is asked to fetch ([`crate::Services::ews_fetch`]).
pub struct EwsFetchJob {
    pub request: EwsFetchRequest,
    /// As for a run ([`EwsJob::secret`]).
    pub secret: mailcraft_model::secret::Secret,
    pub cancel: Arc<AtomicBool>,
}

/// One frame's time for taking in Exchange pieces, shared by the first run and the runs beside it
/// (each piece has the lists made again, ~14 ms on a big mailbox): the first piece of a frame is
/// always taken so the work goes on, the next ones only while the time lasts.
pub(crate) struct EwsFrame {
    started: mailcraft_time::Stopwatch,
    limit: std::time::Duration,
    taken: bool,
}

impl EwsFrame {
    pub(crate) fn new(limit: std::time::Duration) -> Self {
        Self { started: mailcraft_time::Stopwatch::start(), limit, taken: false }
    }

    pub(crate) fn may_take(&self) -> bool {
        !self.taken || self.started.so_far() < self.limit
    }

    pub(crate) fn took(&mut self) {
        self.taken = true;
    }
}

/// Most lines of its problems a run keeps, as many as are shown of an account.
const MAX_TOLD: usize = 60;

impl MailApp {
    /// The password a job of the Exchange server account `account` goes with, when one is at hand:
    /// the one typed this session, or else the one the operating system was asked to remember (what
    /// the background read of the store brought, never the store itself, #613).
    pub(crate) fn ews_secret(&self, account: Id) -> Option<String> {
        let account = self.ews_credential_account(account);
        if let Some(typed) = self.passwords.get(&account) {
            return Some(typed.to_string());
        }
        self.remembered("password", account).map(|p| p.to_string())
    }

    /// Whether the server of the Exchange server account `account` turned its password down and no
    /// other has been typed since (#971): the password dialog says so, and the status bar offers
    /// Sign In Again. (A run that stopped at a certificate isn't one, even when its password is
    /// forgotten after: turning remembering off, say.)
    pub(crate) fn ews_turned_down(&self, account: Id) -> bool {
        self.ews_refused.contains(&account)
            && self.session.mailbox.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Exchange)
            && self.ews_secret(account).is_none()
    }

    /// Ask for the password of the account a Send/Receive the owner asked for was turned down for
    /// while another question was open (`ews_ask_again`), now that none is: `true` when
    /// it asked. Called by the round when nothing else is under way. An account that has a password
    /// again, or is gone, is not asked about.
    pub(crate) fn ask_ews_again(&mut self) -> bool {
        if self.dialog.is_some() {
            return false;
        }
        let Some(account) = self.ews_ask_again.take().filter(|account| self.ews_turned_down(*account)) else { return false };
        let dialog = dialogs::Dialog::open("password", self, &json!({"account": account}));
        self.set_dialog(dialog);
        self.dialog.is_some()
    }

    /// The first Exchange server account, in the folder pane's order, whose server turned its
    /// password down ([`MailApp::ews_turned_down`]), and its address: the one the status bar's Sign
    /// In Again is for.
    pub(crate) fn ews_to_sign_in(&self) -> Option<(Id, String)> {
        if self.ews_refused.is_empty() {
            return None;
        }
        self.session.mailbox.accounts_in_order().into_iter().find(|a| self.ews_turned_down(a.id)).map(|a| (a.id, a.email.clone()))
    }

    /// Reads the online archive `archive` from its server when it is opened, and each time one of
    /// its folders comes on screen (#1818), as Outlook reads it: in the background, and only with a
    /// password at hand (nothing is asked for by itself). Its folder list and the folder on screen.
    /// Not after a read that failed, until the owner asks ([`Self::archive_failed`]).
    pub(crate) fn read_archive(&mut self, archive: Id) {
        // (A run under way, a Graph job without a stream of pieces too, holds the run state this
        // read would take: it waits, and a later frame tries again, #1834 review. So does the copy
        // written before a switch to Graph, #3335.)
        if self.run_under_way()
            || self.graph_switch_copy.is_some()
            || self.offline()
            || self.archive_failed.contains(&archive)
            || self.ews_secret(archive).is_none()
        {
            return;
        }
        let on_screen = self.archive_folder_on_screen().filter(|(_, account)| *account == archive).map_or(0, |(folder, _)| folder);
        match self.archive_reads.get(&archive).copied() {
            // (Leaving its folders reads nothing, but is noted: coming back to one reads it.)
            Some(last) if on_screen == 0 => {
                if last != 0 {
                    self.archive_reads.insert(archive, 0);
                }
                return;
            }
            Some(last) if last == on_screen => return,
            _ => {}
        }
        self.archive_reads.insert(archive, on_screen);
        if let Err(e) = self.start_ews_mail(archive, true, &json!({})) {
            log::info!("ews: the online archive couldn't be read now: {e}");
            self.archive_failed.insert(archive);
        }
    }

    /// Each frame, whatever the folder pane shows (#1834 review): a folder of an online archive
    /// on screen starts the archive's read even when its heading is folded, or the folder was
    /// opened from Favorites or with the folder pane hidden ([`MailApp::read_archive`], with its
    /// guards: offline, a failed read, no password). Leaving an archive's folders is noted for
    /// each archive, so that coming back to one reads it again. Nothing is read when no folder of
    /// an archive is on screen.
    pub(crate) fn archive_tick(&mut self) {
        if self.archive_reads.is_empty() && !self.session.mailbox.accounts.iter().any(mailcraft_model::Account::is_archive) {
            return;
        }
        let on_screen = self.archive_folder_on_screen().map(|(_, account)| account);
        for (archive, last) in self.archive_reads.iter_mut() {
            if *last != 0 && on_screen != Some(*archive) {
                *last = 0;
            }
        }
        let Some(account) = on_screen else { return };
        if self.offline() || !self.session.mailbox.account(account).is_some_and(mailcraft_model::Account::is_archive) {
            return;
        }
        self.read_archive(account);
    }

    /// The mail folder on screen and its account: Mail in front with File closed (#1834 review:
    /// the folder pane may be hidden). Another module, or File, shows no folder, so leaving an
    /// archive's folder that way is noted and nothing of it is read meanwhile.
    pub(crate) fn archive_folder_on_screen(&self) -> Option<(Id, Id)> {
        if self.session.view.module != mailcraft_engine::Module::Mail || self.ui.backstage {
            return None;
        }
        self.session.mailbox.folder(self.session.view.folder).map(|f| (f.id, f.account))
    }

    /// Whether the last read of the online archive `archive` failed: it isn't read again by itself
    /// until the owner asks (#1818).
    pub fn archive_read_failed(&self, archive: Id) -> bool {
        self.archive_failed.contains(&archive)
    }

    /// Why the online archive `archive` has nothing to show yet, when it isn't on its way: its
    /// last read failed, or there is no password at hand to read it with (#1818).
    pub(crate) fn archive_not_read(&self, archive: Id) -> Option<&'static str> {
        if self.archive_failed.contains(&archive) {
            Some(tl!("The online archive couldn't be read: Refresh to try again"))
        } else if self.ews_secret(archive).is_none() {
            Some(tl!("Send/Receive the mailbox to sign in and read its online archive"))
        } else {
            None
        }
    }

    /// Says once why the online archive of `account` isn't shown, when the automatic setup found it
    /// kept in Exchange Online (#1818): it would need a Microsoft sign-in, and nothing is sent there.
    fn tell_cloud_archive(&mut self, account: Id) {
        let Some(server) = self.session.mailbox.account_mut(account).ok().and_then(|a| a.ews.as_mut()) else { return };
        if !server.cloud_archive || server.cloud_archive_told {
            return;
        }
        server.cloud_archive_told = true;
        self.session.mailbox_changed();
        self.status(tl!("This mailbox's online archive is kept in Microsoft 365, which needs a Microsoft sign-in, so it isn't shown").to_string());
    }

    /// The account whose password a job of `account` goes with: an online archive's owner's
    /// (#1818: it has none of its own), else its own.
    pub(crate) fn ews_credential_account(&self, account: Id) -> Id {
        self.session.mailbox.archive_owner(account).map_or(account, |owner| owner.id)
    }

    /// The server turned the password of `account` down: the next Send/Receive asks for it again,
    /// and no round by itself (nor a read of the calendar, [`crate::ews_calendar`]) goes back until
    /// then. What the system remembered is no good either. The window says so until a sign-in goes
    /// through (#1556). `used` is the password that was turned down, when known: one the owner
    /// typed since is kept for the next run, and none of the rest is so then
    /// ([`MailApp::forget_password_turned_down`], whose answer this gives); the system's copy goes
    /// all the same, which only ever holds one a server took before.
    pub(crate) fn ews_password_refused(&mut self, account: Id, used: Option<&str>) -> bool {
        // (An online archive's sign-in is its owner's, so the owner is the one marked, #1818.)
        let account = self.ews_credential_account(account);
        let counts = self.forget_password_turned_down(account, used);
        if counts {
            self.note_sign_in_needed(account, true);
            self.jmap_refused.insert(account);
            self.ews_refused.insert(account);
        }
        if let (Some(store), Some(a)) = (&self.services.secrets, self.session.mailbox.account(account)) {
            let key = Self::secret_key("password", a);
            store.delete(&key);
            self.secret_cache.remove(&key);
        }
        counts
    }

    /// Who a look-up of `account` that goes with the password `secret` signs in as: noted when it
    /// starts, for [`Self::ews_password_refused_with`].
    pub(crate) fn ews_signs_in_with(&self, account: Id, secret: &str) -> SignedInWith {
        (self.signer(self.ews_credential_account(account)), secret.to_string())
    }

    /// The server of `account` turned down `used`, what a look-up or a download went with: its password is
    /// forgotten as [`Self::ews_password_refused`] says, unless the owner has given another
    /// meanwhile, which is kept, or changed how the account signs in (#1556).
    pub(crate) fn ews_password_refused_with(&mut self, account: Id, used: &SignedInWith) {
        if self.ews_secret(account).as_deref() == Some(&*used.1) && self.ews_signs_in_with(account, &used.1) == *used {
            self.ews_password_refused(account, Some(&used.1));
        }
    }

    /// A Send/Receive of the Exchange server account `account`; `p` may carry the password the owner
    /// has just typed, `inboxPass` asks for the Inbox alone and `light` for the Inbox and the
    /// folder on screen ([`crate::ews_folder_look`]: quiet, with no row in Send/Receive Progress and
    /// nothing in the status line). Asks for the password the first time.
    pub(crate) fn start_ews_mail(&mut self, account: Id, quiet: bool, p: &Value) -> Result<Value, String> {
        // What was done to it is going up beside another run: never two runs for one account at once.
        if self.ews_extra_for(account) {
            return Err(tl!("Send/Receive is already running").to_string());
        }
        // (An online archive signs in as its owner, #1818: the password asked for is the owner's.)
        let holder = self.ews_credential_account(account);
        if let Some(typed) = p.get("password").and_then(Value::as_str).filter(|typed| !typed.is_empty()) {
            self.passwords.insert(holder, typed.into());
            // The password dialog that a read of an online archive asks with is its owner's, and
            // runs the owner's Send/Receive: the archives it holds are read again with it (the
            // folder on screen once this run is through), not only after another Refresh (#2156
            // review).
            self.read_archives_again(holder);
        }
        // An online archive whose read failed is read again only when the owner asks, never by a
        // round by itself (#1834 review).
        if quiet && self.archive_failed.contains(&account) {
            return Err(tl!("The online archive couldn't be read: Refresh to try again").to_string());
        }
        // (An account its server turned down stays so until a password is typed for it: the
        // dialog says why it asks, and the status bar keeps Sign In Again if it is closed.)
        let Some(secret) = self.ews_secret(account) else {
            let dialog = dialogs::Dialog::open("password", self, &json!({"account": holder}));
            return self.ask_in(dialog, "password");
        };
        // The owner asked: a password turned down before is tried again.
        if !quiet {
            self.jmap_refused.remove(&account);
            self.ews_refused.remove(&account);
            // (An archive's sign-in is its owner's, and so is a password turned down for it, #1818;
            // a read of it that failed is tried again too.)
            self.jmap_refused.remove(&holder);
            self.ews_refused.remove(&holder);
            self.archive_failed.remove(&account);
        }
        let inbox_pass = p.get("inboxPass").and_then(Value::as_bool).unwrap_or(false);
        // (A light look at the folder on screen, `crate::ews_folder_look`.)
        let look = p.get("light").and_then(Value::as_bool).unwrap_or(false);
        // A run nobody asked for that was started only to tell the server what changed here reads
        // nothing, and one its server's news of new mail started reads the Inbox and the folder on
        // screen ([`mailcraft_engine::sync_driver::RoundDriver::light_next`]): not every folder, the
        // calendar and the contacts again for each message moved or arriving (#2594). (Each mark
        // is taken once the run has started, so that it is not left for a run the owner asks
        // for, nor lost with a run that doesn't start. With both, the news wins: a run called off
        // to go up first keeps its mark, and news that came meanwhile is read. And while a change
        // to the calendar or the contacts waits to go up, which only a run of every folder takes,
        // neither: the run reads every folder, as before, #3027 review.)
        let marked = |marks: &std::collections::HashSet<Id>| quiet && !inbox_pass && marks.contains(&account);
        let (light_marked, push_marked) = (marked(&self.session.driver.round.light_next), marked(&self.session.driver.round.push_only_next));
        let changes_due = (light_marked || push_marked) && mailcraft_engine::cmd::ews_directory::directory_changes_due(&self.session, account);
        let light_next = light_marked && !changes_due;
        let push_only = push_marked && !look && !light_next && !changes_due;
        let light = look || light_next;
        let params = json!({"account": account, "background": quiet, "inboxPass": inbox_pass, "light": light, "pushOnly": push_only});
        let request = match self.session.run("sync.ewsRequest", &params) {
            Ok(request) => request,
            // (Its folders aren't the server's yet: a run that lists them, which is a whole one.)
            Err(_) if push_only => {
                let params = json!({"account": account, "background": quiet, "inboxPass": inbox_pass, "light": light});
                self.session.run("sync.ewsRequest", &params).map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        };
        let mut request: EwsMailRequest = serde_json::from_value(request).map_err(|e| e.to_string())?;
        // (Whether it only goes up is the request's to say: one refused for folders not yet listed
        // was asked again as a whole run, which reads every folder, #3027 review.)
        let push_only = request.push_only;
        // A certificate a file trusts counts once the owner has confirmed the file (AU3-02).
        if self.unconfirmed {
            request.trusted.clear();
        }
        if self.services.ews.is_none() {
            return Err(tl!("This build can't connect to mail servers").to_string());
        }
        let cancel = self.services.sync_cancel.begin();
        // A read of the calendar alone may have been asked for before what this run sends: it is
        // called off, and the run reads the calendar itself (#1274).
        self.ews_calendar_stop();
        let sent = Some(secret.as_str().into());
        // (Only a run of every folder reads the folder on screen next, `crate::ews_folder_look`.)
        let follows = request.scope == EwsScope::All && !request.inbox_pass && !request.push_only;
        // What it sends is marked so, on disk, before it leaves (AU3-26).
        let job = EwsJob { request, secret: secret.into(), cancel, on_screen: self.ews_on_screen.clone() };
        let pieces = self.hand_ews(account, job)?;
        // (The run has started, or waits for the mailbox to be saved first: its marks are taken,
        // and go back if that save fails, [`MailApp::ews_marks_back`], #3027 review.)
        self.session.driver.round.light_next.remove(&account);
        self.session.driver.round.push_only_next.remove(&account);
        (self.sync_refused, self.sync_password, self.ews_run_trouble, self.ews_run_stopped) = (false, sent, false, false);
        self.sync_password_kept = false;
        // (An online archive signs in as its owner, #1818.)
        self.sync_signer = self.signer(holder);
        self.ews_run_said.clear();
        self.ews_run_follows = follows;
        self.ews_run_marks = (push_only, light_next);
        self.ews_run_took = (push_marked, light_marked);
        // (Something made here while the run is under way calls it off to go up first, as a Microsoft account's does.)
        self.sync_run = Some((account, Some(self.waiting_to_go(account)), false, quiet));
        self.sync_rx = Some(MailRun::Ews { account, opening: self.session.openings(), pieces });
        // (A light look at the folder on screen is quiet: no row of Progress, no word in the status line.)
        if look && quiet {
            return Ok(json!({"started": true, "account": account, "ews": true, "light": true}));
        }
        // (Send/Receive Progress: under way from now, the server's folders first.)
        self.session.sync_progress.phase(account, if inbox_pass { SyncPhase::Inbox } else { SyncPhase::Folders });
        self.session.sync_status = tl!("Sending and receiving…").to_string();
        Ok(json!({"started": true, "account": account, "ews": true}))
    }

    /// The round's marks the run of `whose` took go back for its next run: one called off to go up
    /// first, or one that waited for the mailbox to be saved and never went (#3027 review). All it
    /// took, not only those it went by: one that read every folder because a change to the
    /// calendar or the contacts waited to go up leaves them as they were too. (Read, not taken:
    /// the answer that stands in for a run that never went is still the marked run's, and read no
    /// folder, so what File > Info says of them stays as it was. The next run sets its own,
    /// [`MailApp::start_ews_mail`].)
    fn put_run_marks_back(&mut self, whose: Id) {
        let (push_only, light) = self.ews_run_took;
        if push_only {
            self.session.driver.round.push_only_next.insert(whose);
        }
        if light {
            self.session.driver.round.light_next.insert(whose);
        }
    }

    /// The run of `account` that waited for the mailbox to be saved ([`crate::sending`]) doesn't
    /// go: the save failed. When it is the account's Send/Receive (not a run beside it), the
    /// marks it took go back, as for a run that couldn't start (#3027 review).
    pub(crate) fn ews_marks_back(&mut self, account: Id) {
        if matches!(self.sync_rx, Some(MailRun::Ews { account: whose, .. }) if whose == account) {
            self.put_run_marks_back(account);
        }
    }

    /// What the engine said of a piece of a run of `account` that it took in: at the end of a run
    /// that read, the folders it could not read (File › Info names them until the next run), and the
    /// problems it had, each said once a run (`told`: those it said so far). (Also for a run beside
    /// the first, [`crate::ews_push_lane`].)
    pub(crate) fn note_ews_answer(&mut self, account: Id, said: &Value, run_ended: bool, told: &mut Vec<String>) {
        let lines = |key: &str| -> Vec<String> {
            said[key].as_array().map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
        };
        if said["noArchive"] == true {
            let name = self.session.mailbox.account(account).map(|a| a.shown_name(200)).unwrap_or_default();
            self.status(crate::i18n::fmt(tl!("The server has no online archive for this mailbox ({account})"), &[("account", &name)]));
        }
        // (A light look at the folder on screen read two folders: what File › Info says of the
        // others stays as the last whole run left it.)
        if run_ended && !self.folder_look_running(account) {
            self.tell_cloud_archive(account);
            let folders = lines("unreadableFolders");
            if folders.is_empty() {
                self.ews_unreadable.remove(&account);
            } else {
                self.ews_unreadable.insert(account, folders);
            }
        }
        let mut errors = lines("errors");
        errors.retain(|line| {
            // (Past the most, a new line is not passed on: it would be said again at the end.)
            if told.contains(line) || told.len() >= MAX_TOLD {
                return false;
            }
            told.push(line.clone());
            true
        });
        self.note_sync_problems(account, &errors, false);
    }

    /// A run of `account` that read all it was to read is over: nothing is left of the last run's
    /// problems, and what this one `said` stays to be read (a folder the server kept and why, a
    /// change it refused, #3303).
    pub(crate) fn note_ews_run_ended(&mut self, account: Id, said: &[String]) {
        // (What a run that read only some said just before: the folder it says came back is read
        // back by this run, and the line would go before it could be read.)
        let mut said = said.to_vec();
        for line in self.ews_carried.remove(&account).unwrap_or_default() {
            if said.len() < MAX_TOLD && !said.contains(&line) {
                said.push(line);
            }
        }
        if said.is_empty() {
            self.note_sync_problems(account, &[], true);
            return;
        }
        self.sync_problems.retain(|(a, ..)| *a != account);
        self.keep_sync_problems(account, &said);
    }

    /// A run of `account` that was to read only some is over: what it `said` is said again by the
    /// whole run after it ([`MailApp::note_ews_run_ended`]). (Not of one that was to read
    /// everything and failed: once the next goes through, what stopped it is over.)
    pub(crate) fn note_ews_part_ended(&mut self, account: Id, said: &[String]) {
        // (An account removed meanwhile has nothing to carry.)
        if said.is_empty() || self.session.mailbox.account(account).is_none() {
            return;
        }
        let carried = self.ews_carried.entry(account).or_default();
        for line in said {
            if carried.len() < MAX_TOLD && !carried.contains(line) {
                carried.push(line.clone());
            }
        }
    }

    /// Take in what the Exchange run under way has brought so far, a few pieces a frame (each one
    /// redraws the lists, and the window should stay quick); the last one ends the run. Called by
    /// [`MailApp::poll_sync`].
    pub(crate) fn poll_ews(&mut self, frame: &mut EwsFrame) {
        loop {
            // (Over the frame's time: what is left waits in the channel, and the window looks again.)
            if !frame.may_take() {
                self.ews_more = true;
                return;
            }
            let Some(MailRun::Ews { account, opening, pieces }) = &self.sync_rx else { return };
            let (account, opening) = (*account, *opening);
            let piece = match pieces.try_recv() {
                Ok(piece) => {
                    frame.took();
                    piece
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    log::warn!("ews mail: the run stopped without its last piece (its thread ended early)");
                    // (A light look at the folder on screen is quiet when it fails too: the log has it.)
                    let quiet_look = self.folder_look_running(account);
                    self.session.end_run_unfinished(account);
                    // (One that only went up read nothing, #3486.)
                    if !self.ews_run_marks.0 {
                        self.archive_run_ended(account, false, &[]);
                    }
                    // (As at a run's end, before [`Self::folder_look_ended`]: what called a light
                    // look off goes at the next look.)
                    self.note_pushed(account);
                    let then = self.folder_look_ended(account);
                    self.sync_rx = None;
                    // A piece said the password was turned down before it stopped (#1556): it goes
                    // as at a run's end, and the account is marked, so the next try asks again.
                    if std::mem::take(&mut self.sync_refused) && self.runs_sign_in(self.ews_credential_account(account)) {
                        let used = self.sync_password.clone();
                        self.ews_password_refused(account, used.as_deref());
                    }
                    self.sync_sign_in_over();
                    if quiet_look {
                        self.folder_look_quiet_end();
                    } else {
                        self.session.sync_status = tl!("Send/Receive stopped unexpectedly").to_string();
                    }
                    self.start_after_folder_look(then);
                    return;
                }
            };
            let (last, whole) = (!piece.partial, piece.whole);
            // (An online archive's run reads only part of it and is never `whole`: it went through
            // when nothing went wrong in any piece of it, #1834 review.)
            self.ews_run_trouble |= !piece.errors.is_empty() || piece.auth_refused || !piece.blocked.is_empty();
            self.ews_run_stopped |= piece.stopped;
            // Another mailbox took the place of the one the run was for: its accounts are other
            // accounts, whatever their ids and addresses, and what the run brings is nobody's. The
            // run is called off, and what comes of it until its end is thrown away.
            if opening != self.session.openings() {
                self.services.sync_cancel.store(true, Ordering::Relaxed);
                if last {
                    (self.sync_rx, self.sync_run, self.sync_refused) = (None, None, false);
                    // (Another mailbox: nothing of the folder look is about it any more.)
                    let _ = self.folder_look_ended(account);
                    self.sync_sign_in_over();
                    self.session.sync_status.clear();
                    return;
                }
                continue;
            }
            // (A piece of a run for the address or server the account had before, edited while the
            // run was under way, says nothing of its sign-in: the engine doesn't take it in either.)
            let ours = self.runs_sign_in(self.ews_credential_account(account))
                && mailcraft_engine::cmd::ews_mail::run_is_for(&self.session.mailbox, account, &piece.email, &piece.url, &piece.username);
            self.sync_refused |= ours && piece.auth_refused;
            // New mail may be waiting to be fetched whole: the background looks again.
            if !piece.pages.is_empty() {
                self.session.driver.fetch.wake();
            }
            let untrusted = !piece.untrusted.is_empty();
            self.ews_run_trouble |= untrusted;
            // The server answered with its folders or its mail: it took the password (#802).
            if piece.server_answered() {
                let holder = self.ews_credential_account(account);
                self.keep_accepted_password(holder);
                // (And the sign-in went through, #1556: an online archive's is its owner's.)
                if ours && !self.sync_refused {
                    self.note_sign_in_needed(holder, false);
                }
            }
            // What File › Info says: how this run signed in, and a certificate that needs a say.
            if !piece.signed_in_with.is_empty() {
                self.ews_signed_in.insert(account, piece.signed_in_with.clone());
            }
            if untrusted {
                // (Under the mailbox an online archive is of: File › Info shows the owner's card,
                // and the archive signs in with the owner's trust, #1834 review.)
                self.ews_certificate.insert(self.ews_credential_account(account), piece.untrusted.clone());
            }
            // The stretch of the calendar it read counts as read (#1274), once it was taken in.
            let stretch = piece.directory.as_deref().and_then(crate::ews_calendar::read_stretch);
            // (Whether it read the folder on screen, which may have been left to it.)
            let saw = self.folder_look_saw(account, &piece);
            // A light look at the folder on screen leaves Send/Receive Progress and the status as
            // they were: it is quiet ([`crate::ews_folder_look`]).
            let kept = self.folder_look_running(account).then(|| (self.session.sync_progress.clone(), self.session.sync_status.clone()));
            let quiet_look = kept.is_some();
            let (applied, took) = self.take_counted(account, piece, apply_ews_mail);
            let applied_ok = applied.is_ok();
            self.run_line_down(account, took);
            if let Some((progress, status)) = kept {
                (self.session.sync_progress, self.session.sync_status) = (progress, status);
            }
            match applied {
                Ok(said) => {
                    self.folder_look_taken(saw);
                    self.ews_calendar_run_read(stretch, &said);
                    crate::alerts::downloaded(self, &said);
                    // (A run that only went up, or read the Inbox and the folder on screen, read
                    // too little to say which folders can't be read: what File > Info says of
                    // them stays as the last whole run left it, #3027 review.)
                    let limited = self.ews_run_marks.0 || self.ews_run_marks.1;
                    let mut told = std::mem::take(&mut self.ews_run_said);
                    self.note_ews_answer(account, &said, last && !limited, &mut told);
                    self.ews_run_said = told;
                    // (A read is judged as the engine judges it: a change the server refused is
                    // said, but doesn't make the read a failed one, #1834 review. These are the
                    // first run's own: a run beside it keeps its own, `crate::ews_push_lane`.)
                    self.ews_run_trouble |= said["readFailed"].as_bool().unwrap_or(true);
                }
                Err(e) => {
                    self.ews_run_trouble = true;
                    // (A light look at the folder on screen is quiet: what went wrong goes to the
                    // log alone, and the status line stays as it was. The line names no account:
                    // the run carries the sign-in, so code scanning counts anything taken from it
                    // as a secret.)
                    if quiet_look {
                        log::warn!("ews mail: a piece of the read of the folder on screen couldn't be taken in");
                    } else {
                        self.status(e.to_string());
                    }
                    self.session.driver.sending.doubted();
                    // A piece that was refused is not skipped over: the run is called off, and the
                    // pages after it (read from the state it would have kept) are left out by the
                    // engine, whichever of them still come ([`apply_ews_mail`]).
                    if !last {
                        self.services.sync_cancel.store(true, Ordering::Relaxed);
                    }
                }
            }
            if !last {
                continue;
            }
            // The run is over.
            self.logged_problems.end_run(account, "mail");
            self.sync_rx = None;
            // What it sent is filed, and what it didn't is known not to have gone (AU3-26).
            self.session.send_run_answered(account);
            // (Whether it was called off to be started again, before that is taken: below.)
            let restarts = matches!(self.sync_run, Some((_, _, true, _)));
            // (Whether the owner asked for this run, or it came by itself.)
            let asked = matches!(self.sync_run, Some((_, _, _, false)));
            let said = std::mem::take(&mut self.ews_run_said);
            // (A run whose last piece couldn't be taken in ended nothing: it leaves what was carried.)
            let went_through = whole && applied_ok;
            // Called off for something else (a shared mailbox's first read): it goes on after.
            if let Some((whose, _, true, quiet)) = self.sync_run.take() {
                self.session.driver.round.queue.push_front((whose, quiet));
                self.put_run_marks_back(whose);
            }
            // (Only a refusal of the sign-in the account still has, #1556 review: one edited after
            // the refusal came keeps its password and its mark.)
            if std::mem::take(&mut self.sync_refused) {
                if !self.runs_sign_in(self.ews_credential_account(account)) {
                    log::info!("ews mail: the sign-in turned down was the one the account had before an edit; nothing forgotten");
                } else {
                    let used = self.sync_password.clone();
                    let counts = self.ews_password_refused(account, used.as_deref());
                    // A run the owner asked for asks for the password again at once, rather than only
                    // say it was turned down (#971); a question already open (Add Account's last page,
                    // say) is left as it is, and the password is asked for once it is closed. A round
                    // by itself asks nothing: the status bar offers Sign In Again. (An online archive's
                    // password is its owner's, #1818. Not when another was typed meanwhile.)
                    let holder = self.ews_credential_account(account);
                    let asked = asked && counts;
                    if asked && self.dialog.is_none() {
                        let dialog = dialogs::Dialog::open("password", self, &json!({"account": holder}));
                        self.set_dialog(dialog);
                    } else if asked {
                        self.ews_ask_again = Some(holder);
                    }
                }
            } else if untrusted {
                // The certificate question comes first (File › Info): no round by itself tries again.
                self.jmap_refused.insert(account);
            } else if went_through {
                // It went through: that password is worth remembering (when the owner lets it be,
                // and no piece said so before), and nothing is left of the last run's problems.
                self.keep_accepted_password(account);
                self.ews_certificate.remove(&account);
                self.note_ews_run_ended(account, &said);
            } else if !self.ews_run_follows {
                self.note_ews_part_ended(account, &said);
            }
            // (Stopped to make way for something that goes first, and started again after it, a
            // read isn't a failed one: it goes on when it starts again, #1834 review. Stopped by
            // the owner, or by anything else, it is. One that only went up read nothing, and says
            // nothing of the reads, #3486.)
            let push_only = self.ews_run_marks.0;
            let stopped = std::mem::take(&mut self.ews_run_stopped);
            let trouble = std::mem::take(&mut self.ews_run_trouble);
            if !push_only && !(restarts && stopped && !trouble) {
                self.archive_run_ended(account, !trouble && !stopped, &said);
            }
            self.sync_sign_in_over();
            self.note_pushed(account);
            if quiet_look {
                self.folder_look_quiet_end();
            }
            let then = self.folder_look_ended(account);
            self.start_after_folder_look(then);
            return;
        }
    }

    /// Take in `piece` of a run of `account` with `apply` ([`apply_ews_mail`]): what that answered,
    /// and how much of what waited to go the piece took when it says what became of something the
    /// run took up ([`says_what_went_up`]; else none). What waits is counted before and after at
    /// one time, so that a message whose Send time comes while the piece is taken in counts as
    /// still waiting both times, not as one taken up less (#2950 review).
    pub(crate) fn take_counted<R>(
        &mut self,
        account: Id,
        piece: EwsMailResult,
        apply: impl FnOnce(&mut mailcraft_engine::Session, EwsMailResult) -> R,
    ) -> (R, usize) {
        let now = self.session.now();
        let before = says_what_went_up(&piece).then(|| self.waiting_to_go_at(account, now));
        let applied = apply(&mut self.session, piece);
        let took = before.map_or(0, |before| before.saturating_sub(self.waiting_to_go_at(account, now)));
        (applied, took)
    }

    /// The run under way of `account` took in a piece that took up `took` of what waited to go
    /// ([`MailApp::take_counted`]): that lowers the line a change of the owner's is told by
    /// ([`MailApp::auto_sync`]). The line is what waited when the run began, and the run takes that
    /// up first: left where it was, a message the owner sends afterwards doesn't cross it, and
    /// waits in the Outbox for the whole read to end. Lowered only by what the piece itself took,
    /// so that what the owner did meanwhile still counts.
    pub(crate) fn run_line_down(&mut self, account: Id, took: usize) {
        if took == 0 {
            return;
        }
        if let Some((whose, Some(line), called_off, quiet)) = self.sync_run
            && whose == account
        {
            self.sync_run = Some((whose, Some(line.saturating_sub(took)), called_off, quiet));
        }
    }

    /// A password was typed for `owner`: each online archive it holds whose read failed, or that
    /// was read already, is read again ([`Self::read_archive`]) rather than wait for a Refresh.
    fn read_archives_again(&mut self, owner: Id) {
        let held: Vec<Id> = self
            .session
            .mailbox
            .accounts
            .iter()
            .filter(|a| a.is_archive() && a.id != owner && self.ews_credential_account(a.id) == owner)
            .map(|a| a.id)
            .collect();
        for archive in held {
            self.archive_failed.remove(&archive);
            self.archive_reads.remove(&archive);
        }
    }

    /// A run of `account` ended, `read` when it went through, `said` what it told the owner
    /// (a change the server refused, say): for an online archive, whether it is read
    /// again by itself (#1818). One that failed waits for the owner to ask.
    pub(crate) fn archive_run_ended(&mut self, account: Id, read: bool, said: &[String]) {
        if !self.session.mailbox.account(account).is_some_and(mailcraft_model::Account::is_archive) {
            return;
        }
        if read {
            self.archive_failed.remove(&account);
            // (Never `whole`, so the end of a run that went well clears what earlier ones said
            // went wrong here, #1834 review; not what this one said.)
            self.note_ews_run_ended(account, said);
        } else {
            self.archive_failed.insert(account);
        }
    }
}

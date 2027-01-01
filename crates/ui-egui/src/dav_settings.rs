// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars and Contacts (#209, D7): where an account's calendars and contacts are kept, the
//! name they sign in with, and whether they have a password of their own, in File › Info.
//!
//! The dialog collects what `account.davSet` takes and runs it; Stop using these servers runs
//! `account.davOff`. Saving sends nothing itself: the DAV job reads the servers right after, on
//! its own (`dav_job.rs`). Find is the only thing here that sends: the host searches from the typed addresses, or
//! from the account's domain (`dav_find.rs`), asks before the password may go to a host that
//! isn't the owner's, and fills in the homes it found; the owner then saves them. A password typed here is never a command's parameter. It is held in memory for the origin
//! the field names ([`MailApp::hold_dav_password`]), and for no other: calendars and contacts on
//! one server (Infomaniak's) share it, and contacts on another server ask for their own in File ›
//! Info (`dav_password_ask.rs`). It is remembered only once that server took it, as the owner
//! allows (`dav_secret_read.rs`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use egui::Ui;
use mailcraft_engine::cmd::dav_account::{answer_sending, may_have};
use mailcraft_model::{
    Account, AccountKind, DavFindFailure, DavFindQuestion, DavFound, DavProblem, Id, OAuthProvider, is_google_host, origin_of, provider,
};
use serde_json::{Value, json};

use crate::dav_find::{DavFindEvent, DavFindJob};

use crate::MailApp;
use crate::dialogs::{Dialog, Question, buttons, window};
use crate::mailbox_encryption::by_owner;
use crate::theme::{Tokens, regular};

/// The dialog's state: what the owner is typing.
pub struct DavSettings {
    pub(crate) account: Id,
    pub(crate) calendars: String,
    pub(crate) contacts: String,
    /// The whole lists of homes the two fields stand for (what is kept, or what Find found): the
    /// field shows the first, and an untouched field keeps them all.
    pub(crate) calendar_homes: Vec<String>,
    pub(crate) contact_homes: Vec<String>,
    pub(crate) username: String,
    /// The servers want a password of their own (not the account's mail password).
    pub(crate) separate: bool,
    /// They always do, whatever the box says: the account's mail secret never goes to them
    /// ([`mailcraft_model::Account::mail_secret_never_to_dav`]).
    pub(crate) forced: bool,
    /// The password for [`DavSettings::password_origin`], when the servers have their own.
    pub(crate) password: mailcraft_model::secret::Secret,
    /// The origin the field named when the password was typed (`None` before an address was), or
    /// the one Find filled in after the owner said yes to sending the password there.
    pub(crate) typed_for: Option<String>,
    /// The owner clicked the eye: the password is shown until the next click or the dialog's end.
    shown: bool,
    pub(crate) error: String,
    /// The search under way, when the owner pressed Find.
    pub(crate) finding: Option<Finding>,
    /// How the last search ended.
    pub(crate) found: Option<Result<DavFound, DavFindFailure>>,
    /// The credential store was asked again for the mail password ([`DavSettings::ask_store`]).
    store_asked: bool,
    /// The origins the owner saw named besides the fields' own: the addresses a search was asked
    /// with and the hosts the owner said yes to in its questions. A home Find found elsewhere isn't
    /// kept ([`DavSettings::unseen_origins`], #2412).
    seen: Vec<String>,
    /// What the owner changes in these servers' calendars, and contacts, is sent to them: ticked for
    /// a server set up now, else as the owner said.
    pub(crate) send_calendars: bool,
    pub(crate) send_contacts: bool,
    /// Of each, that the owner was never asked and hasn't touched the tick: left so, it isn't
    /// answered by Save either.
    unsaid: (bool, bool),
    /// How high what is under the fields was drawn last (its question and buttons are always in
    /// sight, and the fields scroll in the rest), and what had the keyboard then.
    below: f32,
    focused: Option<egui::Id>,
    /// How many changes still wait for the server Save would put away: the owner is asked first.
    pub(crate) waits: Option<usize>,
    /// The settings that question was about, and how many changes: a yes is for those alone.
    asked_about: Option<(usize, Value)>,
    /// The mailbox it was opened in ([`mailcraft_engine::Session::openings`]): in another, whose
    /// account may have the same id (#503), it does nothing and goes (#2412).
    opening: u64,
}

/// A search under way: what the host tells, where the owner's answers go, and the question open.
pub(crate) struct Finding {
    events: Receiver<DavFindEvent>,
    answers: Sender<bool>,
    cancel: Arc<AtomicBool>,
    pub(crate) question: Option<(String, DavFindQuestion)>,
    /// The addresses and user name the search was asked with: what it found fills the fields
    /// only while they are what the owner left there.
    asked: (String, String, String),
    /// The hosts the owner said yes to sending the password to, as the questions named them.
    agreed: Vec<String>,
    /// The search took the field's password, and it hasn't been typed over since: only that one
    /// may follow to a host the owner said yes to (not the mail password, nor one typed while it
    /// searched).
    carried: bool,
}

/// A dialog that goes away stops its search.
impl Drop for DavSettings {
    fn drop(&mut self) {
        if let Some(finding) = &self.finding {
            finding.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// What became of the dialog this frame.
pub enum Outcome {
    Open,
    Close,
}

/// The most characters of a host's name shown in a question or a label.
const HOST_SHOWN: usize = 80;

/// The host of an origin (or a bare host), as it is shown before a password may go there
/// (`dav.example.org`, with its port when it has one): whole when it fits, else its end, which
/// holds the domain it is in (`…example.org.attacker.example`).
pub(crate) fn host_shown(origin: &str) -> String {
    crate::account_setup::host_shown(origin.strip_prefix("https://").unwrap_or(origin), HOST_SHOWN)
}

impl DavSettings {
    pub(crate) fn name(&self) -> &'static str {
        "davSettings"
    }

    /// For the account `account`, with its settings as they are. `None` while the feature is off,
    /// or for an account that can't have them (`account.davSet`'s own rule).
    pub(crate) fn open(app: &MailApp, account: Id) -> Option<Self> {
        if !app.session.dav_enabled {
            return None;
        }
        let a = app.session.mailbox.account(account).filter(|a| may_have(a))?;
        let server = a.dav.as_ref();
        let first = |homes: Option<&Vec<String>>| homes.and_then(|h| h.first()).cloned().unwrap_or_default();
        Some(Self {
            account,
            calendars: first(server.map(|s| &s.calendar_homes)),
            contacts: first(server.map(|s| &s.contact_homes)),
            calendar_homes: server.map(|s| s.calendar_homes.clone()).unwrap_or_default(),
            contact_homes: server.map(|s| s.contact_homes.clone()).unwrap_or_default(),
            username: server.map(|s| s.username.clone()).unwrap_or_default(),
            // (Another server than the account's own has another password, unless the owner says not.)
            separate: a.dav_own_password() || (server.is_none() && own_calendars_elsewhere(a).is_some()),
            forced: a.mail_secret_never_to_dav(),
            password: Default::default(),
            typed_for: None,
            shown: false,
            error: String::new(),
            finding: None,
            found: None,
            store_asked: false,
            seen: Vec::new(),
            // (A kind that has no address yet starts with its tick, once one is typed.)
            send_calendars: server.is_none_or(|s| s.calendar_homes.is_empty() || s.send_calendars == Some(true)),
            send_contacts: server.is_none_or(|s| s.contact_homes.is_empty() || s.send_contacts == Some(true)),
            unsaid: server.map(|s| s.sending_unasked()).unwrap_or_default(),
            below: 0.0,
            focused: None,
            waits: None,
            asked_about: None,
            opening: app.session.openings(),
        })
    }

    /// A password typed before any address is for the server named when it is first used (Find,
    /// Save): from then on it is that server's. Find filling the address in makes it that host's
    /// only after the owner's yes to sending it there (`follow_agreed`).
    pub(crate) fn bind_typed_password(&mut self) {
        if self.typed_for.is_none() && !self.password.is_empty() {
            self.typed_for = self.password_origin();
        }
    }

    /// A password typed for one origin isn't kept for another: once the address names another
    /// server, the field is emptied for that server's own. (Find filling in a host the owner said
    /// yes to sending this password to makes it that host's first: `follow_agreed`.)
    pub(crate) fn drop_password_of_another_origin(&mut self) {
        if self.typed_for.is_some() && self.typed_for != self.password_origin() {
            self.password.clear();
            self.typed_for = None;
        }
    }

    /// Whether the servers sign in with a password of their own (the box, or an account whose
    /// mail secret never goes to them, whose servers always do).
    pub(crate) fn own_password(&self) -> bool {
        self.separate || self.forced
    }

    /// The password Find signs in with: when the servers have their own, the one typed, else the
    /// one held or remembered for the field's origin; otherwise the account's mail password as the
    /// window has it. `None` when there is none yet.
    pub(crate) fn find_password(&self, app: &MailApp) -> Option<String> {
        if self.own_password() {
            // (A password is for one origin: never sent to a contacts server typed on another.)
            if self.contacts_elsewhere() {
                return None;
            }
            if !self.password.is_empty() {
                // (Typed for another server: not this one's.)
                let theirs = self.typed_for.is_none() || self.typed_for == self.password_origin();
                return theirs.then(|| self.password.to_string());
            }
            return self.password_origin().and_then(|origin| app.dav_own_password_at_hand(self.account, &origin));
        }
        app.mail_password_at_hand(self.account)
    }

    /// The servers take the mail password and the window has none at hand: its copy comes only
    /// from the store's read when the mailbox opened, a Send/Receive the owner started, or one
    /// typed, so one the store held back then (locked, slow) would never come. Opening this window
    /// is the owner's act, as Send/Receive is: the store is asked again, once (a locked one may
    /// ask to be unlocked). Whether a read is out.
    pub(crate) fn ask_store(&mut self, app: &mut MailApp) -> bool {
        if self.own_password() || app.mail_password_at_hand(self.account).is_some() {
            return false;
        }
        if !self.store_asked && app.store_may_know(self.account) {
            self.store_asked = true;
            app.start_secret_read(false);
        }
        app.secret_read.is_some()
    }

    /// Start the search: from the typed addresses, else from the account's domain. Nothing is
    /// sent before this. False when the host can't search, there is no password, or the mailbox
    /// came from a file whose servers the owner hasn't confirmed: the addresses filled in, and the
    /// mail server, are the file's (#2280).
    pub(crate) fn find(&mut self, app: &MailApp) -> bool {
        if app.unconfirmed || self.replaced(app) {
            return false;
        }
        // (Typed before an address, the password is for the server the address names now.)
        self.bind_typed_password();
        let (Some(search), Some(password)) = (app.services.dav_find.as_ref(), self.find_password(app)) else { return false };
        let Some(a) = app.session.mailbox.account(self.account).filter(|a| !self.needs_address(a)) else { return false };
        let (answers, asked) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let job = DavFindJob {
            email: a.email.trim().to_string(),
            mail_host: a.incoming.as_ref().map(|s| s.host.trim().to_string()).unwrap_or_default(),
            username: self.username.trim().to_string(),
            password: password.into(),
            calendars: self.calendars.trim().to_string(),
            contacts: self.contacts.trim().to_string(),
            trusted: a.dav.as_ref().map(|s| s.trusted.clone()).unwrap_or_default(),
            // (The servers' own password is for its origin alone: no other host has it unasked,
            // the mail server and a known provider's included.)
            password_for: self.own_password().then(|| self.password_origin().unwrap_or_default()),
            cancel: cancel.clone(),
            answers: asked,
        };
        self.error.clear();
        self.found = None;
        let asked = (self.calendars.trim().to_string(), self.contacts.trim().to_string(), self.username.trim().to_string());
        // (With the box ticked, a password in the field is the one `find_password` gave.)
        let carried = self.own_password() && !self.password.is_empty();
        self.finding = Some(Finding { events: search(job), answers, cancel, question: None, asked, agreed: Vec::new(), carried });
        true
    }

    /// The owner typed in the password field: it is for the server the field names now, and one
    /// typed while a search is out isn't what the search took.
    pub(crate) fn password_typed(&mut self) {
        self.typed_for = self.password_origin();
        if let Some(finding) = self.finding.as_mut() {
            finding.carried = false;
        }
    }

    /// Take in what the host told since the last frame.
    pub(crate) fn poll(&mut self) {
        let Some(finding) = self.finding.as_mut() else { return };
        loop {
            match finding.events.try_recv() {
                Ok(DavFindEvent::Question { host, why }) => finding.question = Some((host, why)),
                Ok(DavFindEvent::Finished(end)) => {
                    // (An address or user name the owner changed while it searched stays as typed.)
                    let (calendars, contacts, username) = &finding.asked;
                    let untouched = (calendars.as_str(), contacts.as_str(), username.as_str())
                        == (self.calendars.trim(), self.contacts.trim(), self.username.trim());
                    let (agreed, carried) = (std::mem::take(&mut finding.agreed), finding.carried);
                    if let Ok(found) = &end
                        && untouched
                    {
                        if let Some(home) = found.calendar_homes.first() {
                            self.calendars = home.clone();
                            self.calendar_homes = found.calendar_homes.clone();
                        }
                        if let Some(home) = found.contact_homes.first() {
                            self.contacts = home.clone();
                            self.contact_homes = found.contact_homes.clone();
                        }
                        // (The hosts the owner saw: typed, or said yes to. A question names a host
                        // with its port when that isn't 443, and a plain one with its scheme,
                        // which then makes no https origin.)
                        let named = agreed.iter().map(|host| format!("https://{host}/")).chain([calendars.clone(), contacts.clone()]);
                        let seen: Vec<String> = named.filter_map(|address| origin_of(&address)).collect();
                        self.seen.extend(seen);
                        self.follow_agreed(carried, &agreed);
                    }
                    // (What wasn't put in the fields isn't offered as found: Save wouldn't keep it.)
                    self.found = if untouched || end.is_err() { Some(end) } else { None };
                    self.finding = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                // (The host stopped without an end: said as nothing found.)
                Err(TryRecvError::Disconnected) => {
                    self.found = Some(Err(DavFindFailure::Unreachable));
                    self.finding = None;
                    return;
                }
            }
        }
    }

    /// The owner's answer to the open question.
    pub(crate) fn answer(&mut self, yes: bool) {
        if let Some(finding) = self.finding.as_mut()
            && let Some((host, _)) = finding.question.take()
        {
            if yes {
                finding.agreed.push(host);
            }
            let _ = finding.answers.send(yes);
        }
    }

    /// Find filled the field in with a home on another host than the one the password was typed
    /// for, or typed before any address: when the search took that password and the owner said yes
    /// to sending it to that host, the password is that host's now, as the field's label says. A
    /// host the owner said no to, or wasn't asked about, doesn't get it, nor does one typed or
    /// ticked for while it searched: the field is emptied for that host's own password (one typed
    /// for another host when the window next looks, `drop_password_of_another_origin`; one typed
    /// before any address now, as nothing else would keep it from the host Find filled in).
    fn follow_agreed(&mut self, carried: bool, agreed: &[String]) {
        let Some(now) = self.password_origin() else { return };
        if self.password.is_empty() || self.typed_for.as_deref() == Some(now.as_str()) {
            return;
        }
        // (A question names an https host with its port when that isn't 443, as an origin does,
        // and a plain one with its scheme, which no yes here covers.)
        let yes = carried && now.strip_prefix("https://").is_some_and(|host| agreed.iter().any(|yes| yes.eq_ignore_ascii_case(host)));
        if yes {
            self.typed_for = Some(now);
        } else if self.typed_for.is_none() {
            self.password.clear();
        }
    }

    /// The origin the password field is for: the calendars', else the contacts'.
    pub(crate) fn password_origin(&self) -> Option<String> {
        origin_of(self.calendars.trim()).or_else(|| origin_of(self.contacts.trim()))
    }

    /// Whether the contacts are on another server than the calendars (which asks for its own).
    fn contacts_elsewhere(&self) -> bool {
        let card = origin_of(self.contacts.trim());
        card.is_some() && origin_of(self.calendars.trim()).is_some_and(|cal| Some(cal) != card)
    }

    /// Whether Find has nothing to look for until an address is typed: a Google account's own domain
    /// and mail server lead only to Google, which is never asked.
    fn needs_address(&self, a: &Account) -> bool {
        self.calendars.trim().is_empty() && self.contacts.trim().is_empty() && is_google(a)
    }

    /// Whether a contacts address is all there is.
    fn contacts_alone(&self) -> bool {
        self.calendars.trim().is_empty() && !self.contacts.trim().is_empty()
    }

    /// Whether another mailbox took the place of the one the window was opened in.
    pub(crate) fn replaced(&self, app: &MailApp) -> bool {
        app.session.openings() != self.opening
    }

    /// The homes Save keeps (calendars, contacts), and the origins of those it doesn't. A field
    /// as it was stands for its whole list, one the owner changed for what it says. Of a list,
    /// only the homes on an origin the owner saw are kept: the fields', one kept already (saved,
    /// or listed in Confirm servers), one a search was asked with or the owner said yes to. Any
    /// other, which Find found on a host that answered without a password, would be given the
    /// mail password on its first 401 with no one having seen it (#2412).
    fn homes(&self, app: &MailApp) -> ((Vec<String>, Vec<String>), Vec<String>) {
        let kept = app.session.mailbox.account(self.account).and_then(|a| a.dav.as_ref()).map(|d| d.home_origins()).unwrap_or_default();
        let fields = [origin_of(self.calendars.trim()), origin_of(self.contacts.trim())];
        let seen = |origin: &String| kept.contains(origin) || self.seen.contains(origin) || fields.iter().flatten().any(|f| f == origin);
        let mut unseen: Vec<String> = Vec::new();
        let mut homes = |field: &str, list: &[String]| match field.trim() {
            "" => vec![],
            typed if list.first().is_some_and(|first| first == typed) => {
                let mut keep = vec![typed.to_string()];
                for home in list.iter().skip(1) {
                    match origin_of(home) {
                        Some(origin) if seen(&origin) => keep.push(home.clone()),
                        Some(origin) if !unseen.contains(&origin) => unseen.push(origin),
                        _ => {}
                    }
                }
                keep
            }
            typed => vec![typed.to_string()],
        };
        let calendars = homes(&self.calendars, &self.calendar_homes);
        let contacts = homes(&self.contacts, &self.contact_homes);
        ((calendars, contacts), unseen)
    }

    /// The origins of homes Find found that Save doesn't keep: the owner never saw them named.
    pub(crate) fn unseen_origins(&self, app: &MailApp) -> Vec<String> {
        self.homes(app).1
    }

    /// Keep the settings, and hold the password typed for its origin. False, with the reason in
    /// [`DavSettings::error`], when the command refused them; or with the question of what still
    /// waits for the old server ([`DavSettings::waits`]), unless the owner said it may stop (`discard`).
    pub(crate) fn save(&mut self, app: &mut MailApp, discard: bool) -> bool {
        self.waits = None;
        if self.replaced(app) {
            return false;
        }
        self.bind_typed_password();
        self.drop_password_of_another_origin();
        let (calendar_homes, contact_homes) = self.homes(app).0;
        // (A password that couldn't be held under the new settings (the old one under that name is
        // still being removed) is known before anything is kept: the settings stay as they were,
        // and the window, with what was typed, for another Save.)
        let typed = self.own_password() && !self.password.is_empty();
        if typed
            && let Some(origin) = self.password_origin()
            && let Some(mut after) = app.session.mailbox.account(self.account).cloned()
        {
            let mut server = after.dav.clone().unwrap_or_default();
            (server.calendar_homes, server.contact_homes, server.username) =
                (calendar_homes.clone(), contact_homes.clone(), self.username.trim().to_string());
            after.dav = Some(server);
            if MailApp::dav_secret_key(&after, &origin).is_some_and(|key| app.dav_forget_pending(&key)) {
                self.error = tl!("MailCraft is still removing the old password for this server. Try Save again in a moment.").to_string();
                return false;
            }
        }
        let mut params = json!({
            "id": self.account,
            "calendarHomes": calendar_homes,
            "contactHomes": contact_homes,
            "username": self.username.trim(),
            "separatePassword": self.own_password(),
        });
        let waits = mailcraft_engine::cmd::dav_account::would_drop(&app.session, &params);
        let about = Some((waits, params.clone()));
        if waits > 0 && !(discard && self.asked_about == about) {
            (self.waits, self.asked_about) = (Some(waits), about);
            return false;
        }
        if waits > 0
            && let Some(p) = params.as_object_mut()
        {
            p.insert("discard".into(), json!(true));
        }
        if let Err(e) = app.execute("account.davSet", params) {
            self.error = e;
            return false;
        }
        // (A tick left empty that was never asked about is no answer: it is still to be asked.)
        let answer = |on: bool, unsaid: bool| (on || !unsaid).then_some(on);
        // (Nor is one of contacts that aren't read there.)
        let reads_contacts = app.session.mailbox.account(self.account).is_some_and(Account::may_have_contacts_in_dav);
        let contacts = answer(self.send_contacts, self.unsaid.1).filter(|_| reads_contacts);
        let refused = app.answer_from_settings(self.account, answer(self.send_calendars, self.unsaid.0), contacts).err();
        // (A change of the rule drops what was held under the old one now, not at the next tick,
        // which would take the password typed with it for an old one.)
        app.note_dav_own_password(self.account);
        if typed
            && let Some(origin) = self.password_origin()
            && !app.hold_dav_password(self.account, &origin, &self.password)
        {
            // (Kept, but the password couldn't be: the window stays, with it, for another Save.)
            self.error = tl!("MailCraft is still removing the old password for this server. Try Save again in a moment.").to_string();
            return false;
        }
        // (The settings are new: the job may look at once, and what the last one said of the old
        // ones is not theirs.)
        // (Unless they are the ones a server refused, which still holds its reads up.)
        if !app.dav_still_refused(self.account, app.dav.refused.get(&self.account).copied(), crate::now_ms()) {
            app.dav.shown.remove(&self.account);
        }
        app.dav.trouble.remove(&self.account);
        app.dav_contacts_afresh(self.account);
        app.dav.next = 0.0;
        // (The servers are kept, the ticks not: the window stays, and says so, for another Save.)
        let Some(refused) = refused else { return true };
        self.error = refused;
        false
    }
}

/// The most events named in one line of the status bar.
const LOST_NAMED: usize = 5;

/// The changes that still waited for the server of `account` that was put away never go there: the owner
/// is told of which events, with what became of contact changes (`messages`), in a word that stays
/// ([`MailApp::say_dav`]).
pub(crate) fn say_lost(app: &mut MailApp, account: Id, said: &Value) {
    let titles = |key: &str| -> (usize, String) {
        let list: Vec<&str> = said.get(key).and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let mut titles = list.iter().take(LOST_NAMED).map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ");
        if list.len() > LOST_NAMED {
            titles.push_str(", …");
        }
        (list.len(), titles)
    };
    let mut lines = Vec::new();
    let (n, lost) = titles("lost");
    if n > 0 {
        let text = tln!(
            n,
            "A change wasn't sent to the previous calendar server: {titles}. What you wrote is kept in a calendar on this computer.",
            "Changes to {n} events weren't sent to the previous calendar server: {titles}. What you wrote is kept in a calendar on this computer."
        );
        lines.push(crate::i18n::fmt(&text, &[("titles", &lost)]));
    }
    let (n, deleted) = titles("notDeleted");
    if n > 0 {
        let text = tln!(
            n,
            "Something you deleted here wasn't deleted on the previous calendar server, and is still there: {titles}.",
            "{n} things you deleted here weren't deleted on the previous calendar server, and are still there: {titles}."
        );
        lines.push(crate::i18n::fmt(&text, &[("titles", &deleted)]));
    }
    lines.extend(crate::dav_answers::given_up(said, true));
    lines.extend(crate::dav_contacts_job::messages(said));
    app.say_dav(account, lines);
}

/// What is a preview about calendar and contacts servers (#209), and that nothing goes up in a
/// session that only reads them.
pub(crate) fn preview(may_send: bool) -> &'static str {
    if may_send {
        tl!("Preview: keep a backup of calendars and contacts you can't lose.")
    } else {
        tl!("Preview: MailCraft was started so that it only reads calendars and contacts from these servers and sends nothing to them.")
    }
}

/// What of the owner's changes goes to the account's servers, and how many still wait, in words.
/// `None` for an account without servers, or while nothing may go to any ([`preview`]).
pub(crate) fn sending(app: &MailApp, a: &Account) -> Option<String> {
    let dav = a.dav.as_ref()?;
    let (events, contacts) = mailcraft_engine::cmd::dav_sync::waiting(&app.session, a.id, None);
    let n = events.saturating_add(contacts);
    let (calendars, people) = (dav.send_calendars == Some(true), dav.send_contacts == Some(true));
    // (Of one kind alone, the other isn't spoken of.)
    let line = match (calendars, people) {
        _ if !app.session.dav_may_send() => None,
        (on, _) if !a.contacts_in_dav() => Some(on),
        (_, on) if dav.calendar_homes.is_empty() => Some(on),
        (one, other) if one == other => Some(one),
        _ => None,
    };
    let line = match (line, calendars) {
        _ if !app.session.dav_may_send() => None,
        (Some(true), _) => Some(tl!("Your changes are sent to the server.")),
        (Some(false), _) => Some(tl!("Nothing is sent to the server: Change… lets your changes be sent.")),
        (None, true) => Some(tl!("Changes to calendars are sent to the server. Contacts can only be read here.")),
        (None, false) => Some(tl!("Changes to contacts are sent to the server. Calendars can only be read here.")),
    };
    let waits = (n > 0).then(|| {
        // (What waits for one that is off waits until it is on again.)
        let held = !app.session.dav_may_send() || (events > 0 && !calendars) || (contacts > 0 && !people);
        if held {
            tln!(n, "{n} change waits, and is only sent once sending is on.", "{n} changes wait, and are only sent once sending is on.")
        } else {
            tln!(n, "{n} change is waiting to be sent.", "{n} changes are waiting to be sent.")
        }
    });
    let said: Vec<String> = line.map(str::to_string).into_iter().chain(waits).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

/// The question before the account's servers are put away while changes, or answers to meetings, still wait for them.
/// `None` when none does.
pub(crate) fn stop_question(app: &MailApp, a: &Account) -> Option<Question> {
    let (events, contacts) = mailcraft_engine::cmd::dav_sync::waiting(&app.session, a.id, None);
    let n = events.saturating_add(contacts);
    let text: Vec<String> = (n > 0).then(|| waits_text(n)).into_iter().chain(crate::dav_answers::under_way(&app.session.mailbox, a.id)).collect();
    (!text.is_empty()).then(|| Question {
        cancel: Some(tl!("Keep Using Them").to_string()),
        ..Question::new(tl!("Stop Using These Servers?"), text.join(" "), tl!("Stop Without Sending"), json!({"discard": true}))
    })
}

fn waits_text(n: usize) -> String {
    tln!(
        n,
        "{n} change you made here hasn't been sent to the server yet, and won't be. New and changed items stay on this computer, but something you deleted here is still on the server.",
        "{n} changes you made here haven't been sent to the server yet, and won't be. New and changed items stay on this computer, but anything you deleted here is still on the server."
    )
}

/// The owner's answer to the question, and nobody else's: refused for the control channel, a script
/// and an agent, and input the control channel injected answers nothing. No command of the engine gives it.
pub(crate) const COMMAND: &str = "ui.davSend";

impl MailApp {
    /// Of the calendars and of the contacts of `a`, whether the owner is to be asked if what is
    /// changed here goes to their server: it has a home, no answer was given, and the server lets
    /// something of that kind be changed (nor is one that was never read asked about).
    fn dav_unasked(&self, a: &Account) -> (bool, bool) {
        let Some(d) = a.dav.as_ref().filter(|_| may_have(a)) else { return (false, false) };
        let writable = |contacts: bool| d.collections.iter().any(|c| c.contacts == contacts && !c.read_only);
        let (calendars, contacts) = d.sending_unasked();
        (calendars && writable(false), contacts && a.contacts_in_dav() && writable(true))
    }

    /// Of [`MailApp::dav_unasked`], what wasn't asked about in this session yet.
    fn dav_to_ask(&self, a: &Account) -> (bool, bool) {
        let (calendars, contacts) = self.dav_unasked(a);
        let Some(about) = self.dav_asked_about(a.id).filter(|_| calendars || contacts) else { return (false, false) };
        let new = |contacts: bool| !self.dav.put_off.contains(&(about.clone(), contacts));
        (calendars && new(false), contacts && new(true))
    }

    /// Each frame: puts the question of whether changes made here go to an account's servers, once
    /// in a session for each account's calendars and contacts, and never again once it is answered. (Looked for once after
    /// each change, not in each frame.)
    pub(crate) fn dav_question_tick(&mut self) {
        if !self.session.dav_may_send() || self.services.dav.is_none() || self.unconfirmed || !self.ask_window().is_free() {
            return;
        }
        let now = (self.session.openings(), self.session.rev());
        if self.dav.looked == Some(now) {
            return;
        }
        let asks = |a: &Account| self.dav_to_ask(a) != (false, false);
        match self.session.mailbox.account_rows().iter().map(|r| r.account()).find(|a| asks(a)).map(|a| a.id) {
            Some(account) => self.ask_dav_sending(account),
            None => self.dav.looked = Some(now),
        }
    }

    /// For a stand-in host (the screenshot example): the first account with servers has `answer` to
    /// both; without one it is asked.
    #[doc(hidden)]
    pub fn stand_in_dav_answer(&mut self, answer: Option<bool>) {
        let Some(id) = self.session.mailbox.account_rows().iter().map(|r| r.account()).find(|a| a.dav.is_some()).map(|a| a.id) else { return };
        if let Some(d) = self.session.mailbox.account_mut(id).ok().and_then(|a| a.dav.as_mut()) {
            (d.send_calendars, d.send_contacts) = (None, None);
        }
        match answer {
            Some(_) => drop(answer_sending(&mut self.session, id, answer, answer)),
            None => self.ask_dav_sending(id),
        }
    }

    /// Puts the question for `account`, of the kinds not answered yet; not again by itself in this
    /// session. It names every server the answer is for.
    pub(crate) fn ask_dav_sending(&mut self, account: Id) {
        let Some(a) = self.session.mailbox.account(account) else { return };
        let (calendars, contacts) = match self.dav_to_ask(a) {
            (false, false) => self.dav_unasked(a),
            new => new,
        };
        let Some(d) = a.dav.as_ref().filter(|_| calendars || contacts) else { return };
        let mut servers: Vec<String> = Vec::new();
        for (homes, asked) in [(&d.calendar_homes, calendars), (&d.contact_homes, contacts)] {
            for origin in homes.iter().filter(|_| asked).filter_map(|home| origin_of(home)) {
                let host = host_shown(&origin);
                if !servers.contains(&host) {
                    servers.push(host);
                }
            }
        }
        let text = match (calendars, contacts) {
            (true, true) => tl!(
                "MailCraft can now send what you change in the calendars and contacts of {account} to {server}, so your other devices see it too. Until you say so, they can only be read here. You can change this in File › Info."
            ),
            (true, false) => tl!(
                "MailCraft can now send what you change in the calendars of {account} to {server}, so your other devices see it too. Until you say so, they can only be read here. You can change this in File › Info."
            ),
            _ => tl!(
                "MailCraft can now send what you change in the contacts of {account} to {server}, so your other devices see it too. Until you say so, they can only be read here. You can change this in File › Info."
            ),
        };
        let mut text = crate::i18n::fmt(text, &[("account", &mailcraft_names::shown(&a.email, 254)), ("server", &servers.join(", "))]);
        // (What an earlier version or another answer left waiting goes with a yes.)
        let (events, people) = mailcraft_engine::cmd::dav_sync::waiting(&self.session, account, None);
        let waits = (if calendars { events } else { 0 }).saturating_add(if contacts { people } else { 0 });
        if waits > 0 {
            text.push_str("\n\n");
            text.push_str(&tln!(waits, "{n} change you made here before is sent too.", "{n} changes you made here before are sent too."));
        }
        // (The answer is of the kinds asked about, and says nothing of the other.)
        let said = |yes: bool| match (calendars, contacts) {
            (true, true) => json!({"calendars": yes, "contacts": yes}),
            (true, false) => json!({"calendars": yes}),
            _ => json!({"contacts": yes}),
        };
        let ask = Question {
            more: vec![(tl!("Keep Read-Only").to_string(), said(false))],
            cancel: Some(tl!("Not Now").to_string()),
            ..Question::new(tl!("Send Your Changes to the Server?"), text, tl!("Send My Changes"), said(true))
        };
        let about = self.dav_asked_about(account);
        let params = json!({"account": account, "about": about});
        let asked = [(calendars, false), (contacts, true)].into_iter().filter(|(asked, _)| *asked);
        self.dav.put_off.extend(about.into_iter().flat_map(|about| asked.clone().map(move |(_, kind)| (about.clone(), kind))));
        self.set_dialog(Some(Dialog::Confirm { command: COMMAND.to_string(), params, ask: Box::new(ask) }));
    }

    /// What a question about `account` is about, as a hash: this mailbox and account, its servers and the name
    /// that signs in there.
    fn dav_asked_about(&self, account: Id) -> Option<String> {
        let a = self.session.mailbox.account(account)?;
        let about = a.dav.as_ref()?.asked_about(&a.email);
        Some(crate::unconfirmed::digest(format!("{}\u{1}{account}\u{1}{about}", self.session.openings()).as_bytes()))
    }

    /// The question for `account` is still to be answered.
    fn ask_dav_again(&mut self, account: Id) {
        if let Some(about) = self.dav_asked_about(account) {
            self.dav.put_off.retain(|(put_off, _)| *put_off != about);
        }
        self.dav.looked = None;
    }

    /// The owner's answer for `account`, from the question or its settings. Nobody else's.
    pub(crate) fn answer_dav(&mut self, account: Id, calendars: Option<bool>, contacts: Option<bool>) -> Result<(), String> {
        if !by_owner(self) {
            self.ask_dav_again(account);
            return Err(only_you().to_string());
        }
        let ended = answer_sending(&mut self.session, account, calendars, contacts).map_err(|e| e.to_string())?;
        self.say_dav(account, crate::dav_answers::given_up(&json!({"unsent": ended}), true));
        // (Should the answer be taken away again, by another server and back, it is asked again.)
        if let Some(about) = self.dav_asked_about(account) {
            let said = |kind: bool| if kind { contacts.is_some() } else { calendars.is_some() };
            self.dav.put_off.retain(|(put_off, kind)| *put_off != about || !said(*kind));
        }
        self.dav.looked = None;
        self.note_categories_answers();
        Ok(())
    }

    /// The ticks of the settings window, saved. Where they say what was said before there is nothing
    /// to do, whoever saved it; else only the owner's hand counts.
    fn answer_from_settings(&mut self, account: Id, calendars: Option<bool>, contacts: Option<bool>) -> Result<(), String> {
        let Some(d) = self.session.mailbox.account(account).and_then(|a| a.dav.as_ref()) else { return Ok(()) };
        let news = |home: bool, now: Option<bool>, said: Option<bool>| home && said.is_some() && now != said;
        let new = news(!d.calendar_homes.is_empty(), d.send_calendars, calendars) || news(!d.contact_homes.is_empty(), d.send_contacts, contacts);
        if new { self.answer_dav(account, calendars, contacts) } else { Ok(()) }
    }
}

fn only_you() -> &'static str {
    tl!("Only you can choose whether your changes are sent to a calendar or contacts server: it is never done for a script or an agent")
}

/// `ui.davSend`: the answer. (The question puts it.)
pub(crate) fn ui_command(app: &mut MailApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    if id != COMMAND {
        return None;
    }
    let Some(account) = p.get("account").and_then(Value::as_u64) else { return Some(Err(tl!("`account` is required").to_string())) };
    let given = |kind: &str| p.get(kind).and_then(Value::as_bool);
    let (calendars, contacts) = (given("calendars"), given("contacts"));
    // The answer is about the servers and the sign-in the question was about, and no others.
    let about = app.dav_asked_about(account);
    if by_owner(app) && (about.is_none() || about.as_deref() != p.get("about").and_then(Value::as_str)) {
        app.ask_dav_again(account);
        return Some(Ok(json!({"pending": COMMAND})));
    }
    Some(app.answer_dav(account, calendars, contacts).map(|()| json!({"account": account, "calendars": calendars, "contacts": contacts})))
}

/// What iCloud wants for a password, when the server at `origin` is iCloud's, or, before there is
/// an address, when the account `a` is.
pub(crate) fn icloud_password(a: &Account, origin: Option<&str>) -> Option<&'static str> {
    let icloud = match origin {
        Some(origin) => provider::is_icloud_dav(origin.strip_prefix("https://").unwrap_or(origin)),
        None => {
            let domain = a.email.rsplit('@').next().unwrap_or_default();
            provider::dav_by_domain(domain)
                .or_else(|| provider::dav_by_imap_host(a.incoming.as_ref().map(|s| s.host.as_str()).unwrap_or_default()))
                .is_some_and(|p| p.service == "iCloud")
        }
    };
    icloud.then(|| tl!("iCloud needs an app-specific password, not your Apple Account password."))
}

/// A small dim line under a field.
fn hint(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.label(egui::RichText::new(text).color(t.text_dim).size(11.0));
}

/// What the account's last read of its calendar servers came to, in words; `None` before any did.
pub(crate) fn status(app: &MailApp, a: &Account) -> Option<String> {
    let server = a.dav.as_ref()?;
    // (A refused password that holds reads up first, whichever's it is: the owner can give another.)
    let now = crate::now_ms();
    let (dav, refusal) = (&app.dav, Some(&DavProblem::WrongPassword));
    let holds =
        |contacts: bool, refused: Option<&(u64, f64)>| app.dav_still_refused(a.id, refused.copied(), now) || app.dav_waits(a.id, contacts, now);
    // (What was last said of contacts counts only while they are read.)
    let contacts = dav.contacts.shown.get(&a.id).filter(|_| a.contacts_in_dav());
    let refused = (dav.shown.get(&a.id) == refusal && holds(false, dav.refused.get(&a.id)))
        || (contacts == refusal && holds(true, dav.contacts.refused.get(&a.id)));
    // (Then the calendars' trouble: the contacts' may be the same one.)
    let trouble = refusal.copied().filter(|_| refused).or_else(|| app.dav_trouble(a.id)).or_else(|| {
        contacts.copied().filter(|p| {
            // (What is said of an address without calendars is of the calendars' folder.)
            *p != DavProblem::NotCalendarServer
        })
    });
    let contacts_missing = contacts == Some(&DavProblem::NotCalendarServer);
    let said = match trouble {
        _ if app.dav_sign_in_waits().contains(&a.id) => {
            tl!("Calendars and contacts wait until the mail server accepts the password they share with it.")
        }
        None if contacts_missing => {
            tl!("No contacts were found at the contacts address: it may not be the address books' folder. Check it in Change….")
        }
        // (File › Info's own line asks for a password nothing here has.)
        Some(DavProblem::NeedsPassword) if !app.dav_origins_wanting_password(a.id).is_empty() => return None,
        Some(DavProblem::NeedsPassword | DavProblem::WrongPassword | DavProblem::UnsupportedSignIn) => tl!("The server wouldn't sign in."),
        Some(DavProblem::Certificate) => tl!("The server's certificate isn't trusted, so nothing was sent to it."),
        Some(DavProblem::Unreachable | DavProblem::Busy) => tl!("The server couldn't be reached. MailCraft tries again later."),
        Some(DavProblem::NotCalendarServer) => {
            tl!(
                "No calendars were found at this address: it may not be the calendars' folder. Find, in Change…, looks for the right one. If that finds nothing, clear the address and try Find again."
            )
        }
        Some(DavProblem::Redirected | DavProblem::Refused) => {
            tl!("The address doesn't lead to calendars or contacts. Check it in Change….")
        }
        Some(DavProblem::ServerErrors) => tl!("The server answered some requests with errors. MailCraft asks again later."),
        Some(DavProblem::CutShort) => tl!("The server gives only part of a calendar or an address book at a time: some of it is missing here."),
        Some(DavProblem::Full) => tl!("The mailbox holds as much from this server as it may."),
        Some(DavProblem::None | DavProblem::Limits) | None => {
            // (Address books only where they are read: an Exchange server's account has its contacts there.)
            let n = server.collections.iter().filter(|c| !c.contacts || a.contacts_in_dav()).count();
            if n == 0 {
                return None;
            }
            return Some(tln!(n, "{n} calendar or address book read", "{n} calendars and address books read"));
        }
    };
    Some(said.to_string())
}

/// What of the window's height isn't the fields nor what is under them: its title, its margins and
/// the gaps between; and the least the fields are given.
const AROUND: f32 = 72.0;
const LEAST_FIELDS: f32 = 80.0;

pub fn show(ctx: &egui::Context, d: &mut DavSettings, app: &mut MailApp, t: &Tokens, enter: bool) -> Outcome {
    let watch = app.secret_watch();
    let Some(account) = app.session.mailbox.account(d.account).cloned().filter(|_| !d.replaced(app)) else { return Outcome::Close };
    let who = account.email.trim().to_string();
    let set_up = account.dav.is_some();
    let remember = app.ui.remember_sign_in;
    d.poll();
    d.drop_password_of_another_origin();
    // (The store's answer comes without waking the window: it looks again soon.)
    if d.ask_store(app) {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let can_find =
        app.services.dav_find.is_some() && !d.needs_address(&account) && !app.unconfirmed && d.finding.is_none() && d.find_password(app).is_some();
    let (mut submit, mut close, mut stop, mut find, mut discard, mut answer) = (false, false, false, false, false, None);
    let open = window(ctx, tl!("Calendars and Contacts"), 480.0, |ui| {
        // The fields scroll, so that the questions and the buttons under them are in sight in the
        // smallest window; and what the keyboard comes to is brought into view.
        // (All of that room when they need it: the window by itself would stay as low as it first was.)
        let room = (ui.ctx().content_rect().height() - AROUND - d.below).max(LEAST_FIELDS);
        egui::ScrollArea::vertical().id_salt("dav_fields").min_scrolled_height(room).max_height(room).auto_shrink([false, true]).show(ui, |ui| {
            ui.label(crate::i18n::fmt(tl!("Where the calendars and contacts of {account} are kept"), &[("account", &who)]));
            hint(ui, t, preview(app.session.dav_may_send()));
            let elsewhere = own_calendars_elsewhere(&account);
            if let Some(line) = elsewhere {
                hint(ui, t, line);
            }
            ui.label(tl!("Calendars"));
            crate::text_menu::field(
                ui.add(egui::TextEdit::singleline(&mut d.calendars).hint_text("https://dav.example.org/calendars/ada/").desired_width(f32::INFINITY)),
            );
            ui.label(tl!("Contacts"));
            crate::text_menu::field(
                ui.add(egui::TextEdit::singleline(&mut d.contacts).hint_text("https://dav.example.org/addressbooks/ada/").desired_width(f32::INFINITY)),
            );
            hint(ui, t, tl!("The https:// addresses your provider gives for calendars (CalDAV) and contacts (CardDAV). Either may be left empty."));
            // (Its own server keeps them: an Exchange server's, a JMAP account's, Microsoft's.)
            let reads_contacts = account.may_have_contacts_in_dav();
            let unread = !reads_contacts && d.contacts_alone();
            if !reads_contacts && !d.contacts.trim().is_empty() {
                hint(ui, t, tl!("Contacts at this address aren't read for this kind of account."));
            }
            ui.label(tl!("User name"));
            crate::text_menu::field(ui.add(egui::TextEdit::singleline(&mut d.username).hint_text(who.as_str()).desired_width(f32::INFINITY)));
            hint(ui, t, tl!("Leave it empty to sign in with the account's address."));
            if d.forced {
                d.separate = true;
            }
            ui.add_enabled(!d.forced, egui::Checkbox::new(&mut d.separate, tl!("These servers have a password of their own")));
            if d.forced {
                let exchange = app.session.mailbox.account(d.account).is_some_and(|a| a.kind == AccountKind::Exchange);
                let why = if exchange {
                    tl!("An Exchange server account's password never goes to these servers: they need their own.")
                } else {
                    tl!("This account's sign-in never goes to these servers: they need a password of their own.")
                };
                hint(ui, t, why);
            }
            if d.own_password() {
                // (Before an address is typed or found, the field is for the server Find will find.)
                let room = egui::Margin::from(ui.spacing().button_padding);
                match d.password_origin() {
                    Some(origin) => ui.label(crate::i18n::fmt(tl!("Password for {server}"), &[("server", &host_shown(&origin))])),
                    None => ui.label(tl!("Password")),
                };
                if crate::secret_field::field(ui, d.password.text_mut(), &mut d.shown, watch, room, |edit| edit).changed() {
                    d.password_typed();
                }
                if reads_contacts && d.contacts_elsewhere() {
                    hint(ui, t, tl!("The contacts are on another server: File › Info asks for its password."));
                }
                // (A server nothing is read from isn't signed in to: its password is never taken, nor kept.)
                let said = if remember && !unread {
                    tl!("Once the server has taken it, MailCraft keeps it in your system's credential store, as File › Options lets it.")
                } else {
                    tl!("MailCraft keeps it in memory until you close the app. It is never written to disk.")
                };
                hint(ui, t, said);
            } else {
                hint(ui, t, tl!("The account's mail password is used, and only for these addresses."));
                if app.mail_password_at_hand(d.account).is_none() && app.secret_read.is_none() {
                    hint(
                        ui,
                        t,
                        tl!("MailCraft doesn't have the account's mail password yet: Send/Receive asks for it. Or tick the box above and type it here."),
                    );
                }
            }
            // (Nothing is sent where there is no address, and no tick says so.)
            let tick = |ui: &mut Ui, there: bool, on: &mut bool, unsaid: &mut bool, label: &str| {
                let mut shown = there && *on;
                if ui.add_enabled(there, egui::Checkbox::new(&mut shown, label)).changed() {
                    (*on, *unsaid) = (shown, false);
                }
            };
            tick(ui, !d.calendars.trim().is_empty(), &mut d.send_calendars, &mut d.unsaid.0, tl!("Send my calendar changes"));
            tick(ui, reads_contacts && !d.contacts.trim().is_empty(), &mut d.send_contacts, &mut d.unsaid.1, tl!("Send my contact changes"));
            hint(
                ui,
                t,
                tl!(
                    "Without a tick, these can only be read here. Meetings with other people can be answered here, but not changed yet: change them in your provider's own calendar."
                ),
            );
            if let Some(line) = icloud_password(&account, d.password_origin().as_deref()) {
                hint(ui, t, line);
            }
            if app.services.dav_find.is_some() {
                ui.horizontal(|ui| {
                    let tip = if app.unconfirmed {
                        tl!("This mailbox was opened from a file: confirm its servers first")
                    } else if let Some(line) = elsewhere.filter(|_| d.needs_address(&account)) {
                        line
                    } else if d.own_password() && d.contacts_elsewhere() {
                        tl!("Find signs in to one server at a time: leave one of the two addresses empty, or save and give each server its password in File › Info.")
                    } else if d.find_password(app).is_none() {
                        tl!("Give the password first.")
                    } else {
                        tl!("Look for the servers now.")
                    };
                    // (A greyed button says why too: egui shows a disabled one's own text only.)
                    find = ui.add_enabled(can_find, egui::Button::new(tl!("Find"))).on_hover_text(tip).on_disabled_hover_text(tip).clicked();
                    if d.finding.is_some() {
                        ui.spinner();
                        ui.label(tl!("Searching…"));
                    }
                });
                hint(
                    ui,
                    t,
                    tl!(
                        "Find asks the typed addresses, or else public name servers and the usual places for your address's domain. The password goes only to a server of yours that asks for it, or one you agree to."
                    ),
                );
            }
            match &d.found {
                Some(Ok(found)) => {
                    let line = crate::i18n::fmt(
                        tl!("Found {calendars} and {books}. Save keeps them."),
                        &[
                            ("calendars", &tln!(found.calendars, "{n} calendar", "{n} calendars")),
                            ("books", &tln!(found.address_books, "{n} address book", "{n} address books")),
                        ],
                    );
                    hint(ui, t, &line);
                    let unseen = d.unseen_origins(app);
                    if !unseen.is_empty() {
                        let hosts: Vec<String> = unseen.iter().map(|o| host_shown(o)).collect();
                        hint(
                            ui,
                            t,
                            &crate::i18n::fmt(
                                tl!("Save doesn't keep what was found on {hosts}: MailCraft didn't ask you about it. Type its address to use it."),
                                &[("hosts", &hosts.join(", "))],
                            ),
                        );
                    }
                    if found.passed_over > 0 {
                        hint(
                            ui,
                            t,
                            &tln!(
                                found.passed_over,
                                "{n} other item isn't read (a task list, a plain file)",
                                "{n} other items aren't read (task lists, plain files)"
                            ),
                        );
                    }
                }
                Some(Err(failure)) => {
                    ui.label(egui::RichText::new(crate::dav_find::said(*failure)).color(t.red));
                }
                None => {}
            }
            if let Some(line) = status(app, &account) {
                hint(ui, t, &line);
            }
            if set_up {
                stop = ui.link(tl!("Stop using these servers")).on_hover_text(stop_tip()).clicked();
            }
            if !unread {
                hint(ui, t, tl!("Saving sends nothing itself. MailCraft then reads the servers on its own."));
            }
            let focused = ui.memory(|m| m.focused());
            if focused != d.focused {
                d.focused = focused;
                if let Some(r) = focused.and_then(|id| ui.ctx().read_response(id)).filter(|r| r.layer_id == ui.layer_id()) {
                    ui.scroll_to_rect(r.rect, None);
                }
            }
        });
        let below = ui.cursor().top();
        if let Some((host, why)) = d.finding.as_ref().and_then(|f| f.question.clone()) {
            ui.label(crate::i18n::fmt(crate::dav_find::question(why), &[("host", &host_shown(&host))]));
            ui.horizontal(|ui| {
                if ui.button(tl!("Send It There")).clicked() {
                    answer = Some(true);
                }
                if ui.button(tl!("Don't Send")).clicked() {
                    answer = Some(false);
                }
            });
        }
        if !d.error.is_empty() {
            ui.label(egui::RichText::new(d.error.as_str()).color(t.red));
        }
        if let Some(n) = d.waits {
            ui.label(waits_text(n));
            ui.horizontal(|ui| {
                discard = ui.button(tl!("Save Without Sending")).clicked();
                if ui.button(tl!("Don't Save")).clicked() {
                    d.waits = None;
                }
            });
        }
        hint(ui, t, tl!("Giving an account other servers can't be undone, and nor can anything done before it."));
        let ready = !(d.calendars.trim().is_empty() && d.contacts.trim().is_empty());
        let (ok, cancel) = buttons(ui, tl!("Save"), ready);
        submit = ok || (enter && ready);
        close = cancel;
        let drawn = ui.min_rect().bottom() - below;
        if (drawn - d.below).abs() > 0.5 {
            d.below = drawn;
            ui.ctx().request_repaint();
        }
    });
    if !open || close {
        return Outcome::Close;
    }
    if let Some(yes) = answer {
        d.answer(yes);
    }
    if find {
        d.find(app);
    }
    if stop {
        // (With its question in this window's place when something still waits.)
        let _ = app.run("account.davOff", json!({"id": d.account}));
        return Outcome::Close;
    }
    if (submit || discard) && d.save(app, discard) {
        return Outcome::Close;
    }
    Outcome::Open
}

fn stop_tip() -> &'static str {
    tl!(
        "Forget these addresses and what was read from them. The calendars and contacts on the servers stay as they are. This can't be undone, and nor can anything done before it."
    )
}

/// Where the account's calendars and contacts are, in a line.
fn server_line(a: &Account) -> String {
    let host = a.dav.as_ref().and_then(|server| server.home_origins().first().map(|o| host_shown(o))).unwrap_or_default();
    crate::i18n::fmt(tl!("Calendars and contacts: {server}"), &[("server", &host)])
}

/// Whether the account is Google's, as Find would end its search: the calendars of one can't be read
/// this way, so another server's address is needed.
fn is_google(a: &Account) -> bool {
    let domain = a.email.rsplit_once('@').map_or("", |(_, domain)| domain);
    is_google_host(domain)
        || a.incoming.as_ref().is_some_and(|server| is_google_host(&server.host))
        || a.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Google)
}

/// What to say of an account whose own calendars don't come from a calendar server set up here: a
/// Google one's can't, and a Microsoft sign-in's, an Exchange server's and a JMAP account's come
/// another way. The calendars it is given here are on another server. `None` for any other account.
pub(crate) fn own_calendars_elsewhere(a: &Account) -> Option<&'static str> {
    if is_google(a) {
        return Some(tl!("Google's calendars and contacts can't be read this way. Type the addresses of another server that keeps some for you."));
    }
    let another_way =
        a.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Microsoft) || matches!(a.kind, AccountKind::Exchange | AccountKind::Jmap);
    another_way.then(|| tl!("This isn't for the account's own calendars. Type the address of another server that keeps calendars for you."))
}

/// The account's line in File › Info: where its calendars and contacts are and how the last read
/// went, with a way to set them up or change them. While the feature is off, only what is set up,
/// with a way to stop using it: what was read before stays here and can't be changed.
pub(crate) fn info_row(app: &mut MailApp, ui: &mut Ui, t: &Tokens, a: &Account) {
    if !app.session.dav_enabled && a.dav.is_some() {
        ui.horizontal(|ui| {
            ui.add_space(36.0);
            ui.label(egui::RichText::new(server_line(a)).font(regular(11.5)).color(t.text_dim));
            if ui.link(tl!("Stop using these servers")).on_hover_text(stop_tip()).clicked() {
                let _ = app.run("account.davOff", json!({"id": a.id}));
            }
        });
        ui.add_space(4.0);
    }
    if !app.session.dav_enabled || !may_have(a) {
        return;
    }
    let status = status(app, a);
    ui.horizontal(|ui| {
        ui.add_space(36.0);
        let (line, link) = match a.dav.as_ref() {
            None if own_calendars_elsewhere(a).is_some() => {
                // (Its contacts too, but for one whose own server keeps them.)
                let line = if a.may_have_contacts_in_dav() {
                    tl!("Calendars and contacts from another server: not set up")
                } else {
                    tl!("Calendars from another server: not set up")
                };
                (line.to_string(), tl!("Set Up…"))
            }
            None => (tl!("Calendars and contacts: not set up").to_string(), tl!("Set Up…")),
            Some(_) => (server_line(a), tl!("Change…")),
        };
        ui.label(egui::RichText::new(line).font(regular(11.5)).color(t.text_dim));
        if ui.link(link).on_hover_text(tl!("Where this account's calendars and contacts are kept")).clicked() {
            let _ = app.run("ui.dialog", json!({"name": "davSettings", "id": a.id}));
        }
    });
    let set_up = a.dav.as_ref();
    // (What still waits for the owner's answer is asked, and can be answered here.)
    let preview = (set_up.is_none() || !app.session.dav_may_send()).then(|| preview(app.session.dav_may_send()).to_string());
    for line in [preview, sending(app, a), status].into_iter().flatten() {
        ui.horizontal(|ui| {
            ui.add_space(36.0);
            ui.label(egui::RichText::new(line).font(regular(11.5)).color(t.text_dim));
        });
    }
    ui.add_space(4.0);
}

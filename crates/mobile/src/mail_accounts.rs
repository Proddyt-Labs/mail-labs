// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Accounts over IMAP and SMTP that sign in with a password, on the phone (#2804): the servers an
//! address usually has ([`Core::find_mail_servers`]), adding the account once both servers took
//! the password ([`Core::add_mail_account`]), and typing the password again when a server refused
//! it ([`Core::enter_password`]).
//!
//! - Where the servers are is the engine's `account.preset`, as in the desktop's Add Account: the
//!   providers it knows, else what the domain's own records say (`mailcraft_net::discover`, which
//!   sends the domain and nothing else of the address), else the usual names.
//! - The password comes in as an argument, is held as a [`Secret`] and goes to the two servers and
//!   to Send/Receive ([`mailcraft_host::sync::SendReceive::adopt_password`], which keeps it in the
//!   platform's credential store). It is in no answer, error, event or log line.
//! - Nothing is kept of a set-up that didn't come to its end: the account is added, and the
//!   password kept, in one job on the session's thread after both servers said yes. Dropping the
//!   call before that keeps nothing.
//! - A connection is TLS or STARTTLS; there is no other on the phone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::preset_request;
use mailcraft_host::sync::PasswordKept;
use mailcraft_i18n::Lang;
use mailcraft_model::provider::Discovered;
use mailcraft_model::secret::Secret;
use mailcraft_model::sync::SignInNo;
use mailcraft_model::{Account, AccountKind};
use serde_json::{Value, json};

use crate::queue::{Queue, Shed, Weight};
use crate::{Core, CoreError};

/// The longest password, host name and other field that is taken.
const MOST_PASSWORD: usize = 1024;
const MOST_FIELD: usize = 254;

/// How a connection to a mail server is encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ServerSecurity {
    /// TLS from the first byte.
    Tls,
    /// STARTTLS, which the server must offer.
    StartTls,
}

/// A mail server, as the form has it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MailServer {
    pub host: String,
    pub port: u16,
    pub security: ServerSecurity,
    /// Found in the domain's records, and not under the domain itself: the owner is told before a
    /// password goes there.
    pub outside: bool,
}

/// What an address's account usually takes, for the owner to look at before the password goes out.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MailSetup {
    pub email: String,
    pub username: String,
    pub incoming: MailServer,
    pub outgoing: MailServer,
    /// The provider's name when it is one MailCraft knows; empty otherwise.
    pub service: String,
    /// The servers are the provider's own, or were found in the domain's records; false for a
    /// guess at the usual names.
    pub found: bool,
    /// What the owner should know before typing the password (an app password is wanted), in the
    /// interface language; may be empty.
    pub note: String,
}

/// What looking for an address's servers came to.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MailLookup {
    Servers {
        setup: MailSetup,
    },
    /// Microsoft has this address's mail: it signs in on Microsoft's page.
    Microsoft,
    /// It isn't an address, or is one of an account that is on the phone already.
    Refused {
        reason: String,
    },
}

/// What adding an account, or typing its password again, came to.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MailAccountOutcome {
    /// Both servers took the password: the account is in the mailbox with it.
    Ready { account: u64 },
    /// A server refused the user name or the password; `reason` is what it said.
    PasswordRefused { reason: String },
    /// Anything else (a server that can't be reached, a certificate the system doesn't trust);
    /// `reason` is for the owner.
    Failed { reason: String },
}

/// What the check of an account's servers came to.
enum Checked {
    Good,
    Refused(String),
    /// Not let in, and the server didn't say that the password is wrong, which it may be.
    Unclear(String),
    Failed(String),
}

/// A reply to one call: the queue holds one, never reaches its bound.
impl Shed for Checked {
    fn weight(&self) -> Weight {
        Weight::Actionable
    }
}

/// The records of a domain that were found, one reply to one call.
struct Found(Option<Discovered>);

impl Shed for Found {
    fn weight(&self) -> Weight {
        Weight::Actionable
    }
}

/// Whether the call that asked goes on: taken back when the owner cancels (the app drops the
/// call), until the moment what was asked for is done. One or the other, never both.
#[derive(Clone, Default)]
pub(crate) struct Asked(Arc<Going>);

#[derive(Default)]
struct Going {
    /// Set by a cancel: the check of the servers stops with it.
    cancelled: AtomicBool,
    /// [`Asked::done`] or [`CallOff`] came first.
    settled: AtomicBool,
}

impl Asked {
    /// What was asked for is being done now: false when it was taken back.
    pub(crate) fn done(&self) -> bool {
        !self.0.settled.swap(true, Ordering::AcqRel)
    }
}

/// Takes [`Asked`] back when the call is dropped.
pub(crate) struct CallOff(pub(crate) Asked);

impl Drop for CallOff {
    fn drop(&mut self) {
        if !self.0.0.settled.swap(true, Ordering::AcqRel) {
            self.0.0.cancelled.store(true, Ordering::Release);
        }
    }
}

/// Words for the catalogue, said in the interface language where they are used.
const fn words(text: &'static str) -> &'static str {
    text
}

fn failed(lang: Lang, text: &str) -> MailAccountOutcome {
    MailAccountOutcome::Failed { reason: lang.t(text).to_string() }
}

/// What is known of `domain`'s servers from its own records. Only the domain goes out.
#[cfg(not(any(test, feature = "e2e")))]
fn discover(domain: &str) -> Option<Discovered> {
    mailcraft_net::discover(domain).ok()
}

/// The end-to-end run's: the fake servers.
#[cfg(all(feature = "e2e", not(test)))]
fn discover(domain: &str) -> Option<Discovered> {
    crate::e2e::discovered(domain)
}

/// The tests' own: nobody is asked.
#[cfg(test)]
fn discover(domain: &str) -> Option<Discovered> {
    crate::mail_accounts_tests::discovered(domain)
}

/// The security of a server as `account.add` takes it. In a test's build, and the end-to-end
/// run's, the fake servers on this machine speak no TLS; a release build has no such way.
fn security(server: &MailServer) -> &'static str {
    #[cfg(any(test, feature = "e2e"))]
    if server.host == "127.0.0.1" {
        return "none";
    }
    match server.security {
        ServerSecurity::Tls => "tls",
        ServerSecurity::StartTls => "starttls",
    }
}

fn field(text: &str) -> String {
    text.trim().chars().take(MOST_FIELD).collect()
}

/// A server of `account.preset`'s answer.
fn server_of(v: &Value) -> Option<MailServer> {
    Some(MailServer {
        host: v.get("host")?.as_str()?.to_string(),
        port: u16::try_from(v.get("port")?.as_u64()?).ok()?,
        security: if v.get("security")?.as_str()? == "starttls" { ServerSecurity::StartTls } else { ServerSecurity::Tls },
        outside: v.get("outside").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// `account.preset`'s answer as the form's; `None` for an answer that isn't one.
fn setup_of(email: &str, v: &Value, lang: Lang) -> Option<MailSetup> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    Some(MailSetup {
        email: email.to_string(),
        username: field(text("username")),
        incoming: server_of(v.get("incoming")?)?,
        outgoing: server_of(v.get("outgoing")?)?,
        service: text("service").to_string(),
        found: text("via") != "guess",
        note: if text("note").is_empty() { String::new() } else { lang.t(text("note")).to_string() },
    })
}

/// The account as `account.add` makes it, worked out in a mailbox of its own: what is wrong with
/// the form is said as that command says it, and nothing is added yet.
fn planned(params: &Value) -> Result<Account, CoreError> {
    let mut scratch = Session::empty();
    let id = scratch.run("account.add", params).map_err(CoreError::from)?.get("id").and_then(Value::as_u64).ok_or(CoreError::Internal)?;
    scratch.mailbox.account(id).filter(|a| a.kind == AccountKind::Imap).cloned().ok_or(CoreError::Internal)
}

/// Whether `a` signs in to its servers with a password the owner typed.
pub(crate) fn with_password(a: &Account) -> bool {
    a.kind == AccountKind::Imap && a.oauth.is_none() && a.goa.is_none()
}

/// Whether what the servers said of a password shown to them as `before` signs in is about `now` too.
pub(crate) fn checked_as(before: &Account, now: &Account) -> bool {
    let outgoing = |a: &Account| (a.outgoing_username.clone(), a.outgoing_own_sign_in, a.outgoing_without_sign_in);
    mailcraft_host::job_sign_in::same_sign_in_identity(before, now) && outgoing(before) == outgoing(now)
}

/// (No address is nobody's, though the phone's own folders are an account without one.)
fn known(session: &Session, email: &str) -> bool {
    let email = email.trim();
    !email.is_empty() && session.mailbox.accounts.iter().any(|a| a.email.trim().eq_ignore_ascii_case(email))
}

const ALREADY: &str = words("This account is already on the phone.");

impl Core {
    /// Sign `account` in to both its servers with `password`, the incoming one first: what the first
    /// that didn't take it said, and whether that was the outgoing one.
    async fn check_servers(&self, account: Account, password: Secret, asked: Asked) -> (bool, Checked) {
        let (incoming, outgoing) = (Account { outgoing: None, ..account.clone() }, Account { incoming: None, ..account });
        for (is_outgoing, one) in [(false, incoming), (true, outgoing)] {
            if one.incoming.is_none() && one.outgoing.is_none() {
                continue;
            }
            match self.check_server(one, password.clone(), asked.clone()).await {
                Checked::Good => {}
                no => return (is_outgoing, no),
            }
        }
        (true, Checked::Good)
    }

    /// Sign `account` in to the one server it is given with, on a thread of its own.
    async fn check_server(&self, account: Account, password: Secret, asked: Asked) -> Checked {
        let lang = self.lang();
        let reply = Queue::<Checked>::new();
        let job_reply = reply.clone();
        // (The outgoing server has to take the password as well: one that offers no sign-in hasn't. Not
        // asked of one that takes mail without, nor of one with a password of its own, which this isn't.)
        let shown = !account.outgoing_own_sign_in && !account.outgoing_without_sign_in;
        let job = move || match mailcraft_net::test_account_until(&account, &password, shown.then_some(&*password), &asked.0.cancelled) {
            Ok(()) => Checked::Good,
            Err(e) if e.is_refused_sign_in() => Checked::Refused(e.said().in_lang(lang)),
            Err(e) if e.unclear_sign_in().is_some() => Checked::Unclear(e.said().in_lang(lang)),
            Err(e) => Checked::Failed(e.said().in_lang(lang)),
        };
        // (A panic in the job is an answer, not a wait that never ends.)
        let spawned = std::thread::Builder::new().name("mailcraft-check".to_string()).spawn(move || {
            let stopped = || Checked::Failed(lang.t(words("The check of the mail servers stopped unexpectedly.")).to_string());
            job_reply.push(std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or_else(|_| stopped()));
        });
        let unable = || Checked::Failed(lang.t(words("The check of the mail servers couldn't be started.")).to_string());
        if spawned.is_err() {
            return unable();
        }
        reply.next().await.unwrap_or_else(unable)
    }
}

#[uniffi::export]
impl Core {
    /// Where `email`'s mail servers are and how its owner signs in. A provider MailCraft knows by
    /// the address needs no look-up; for any other the domain's records are asked for (the domain
    /// alone goes out, never the address): call it when the owner presses Continue, not before.
    pub async fn find_mail_servers(&self, email: String) -> Result<MailLookup, CoreError> {
        let lang = self.lang();
        let email = field(&email);
        let (asked, domain) = (email.clone(), email.rsplit_once('@').map(|(_, d)| d.to_string()).unwrap_or_default());
        let first = self
            .call(move |s| {
                if known(s, &asked) {
                    return Ok(Err(ALREADY));
                }
                Ok(s.run("account.preset", &Value::Object(preset_request(&asked, None))).map_err(|_| words("Type your whole e-mail address.")))
            })
            .await?;
        let mut answer = match first {
            Ok(answer) => answer,
            Err(why) => return Ok(MailLookup::Refused { reason: lang.t(why).to_string() }),
        };
        if answer.get("known").and_then(Value::as_bool) != Some(true) {
            let reply = Queue::<Found>::new();
            let job_reply = reply.clone();
            let job = move || Found(discover(&domain));
            let spawned = std::thread::Builder::new().name("mailcraft-discover".to_string()).spawn(move || {
                job_reply.push(std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or(Found(None)));
            });
            // (Nothing found, or nobody reached: the usual names, for the owner to put right.)
            let found = if spawned.is_ok() { reply.next().await.and_then(|f| f.0) } else { None };
            if let Some(found) = found {
                let request = Value::Object(preset_request(&email, Some(&found)));
                answer = self.call(move |s| s.run("account.preset", &request).map_err(CoreError::from)).await?;
            }
        }
        // (An identity provider of the domain's own is the desktop's for now: a password is asked for.)
        if answer.get("provider").and_then(Value::as_str) == Some("microsoft") {
            return Ok(MailLookup::Microsoft);
        }
        setup_of(&email, &answer, lang).map(|setup| MailLookup::Servers { setup }).ok_or(CoreError::Internal)
    }

    /// Add an account over IMAP and SMTP: both servers are signed in to with `password` first, and
    /// only when both took it is the account added, with its password in the platform's credential
    /// store and `settings` for what the phone keeps of its mail. Nothing is kept otherwise, nor
    /// when the call is dropped before that: the servers aren't sent the password after a drop.
    /// (One dropped while the account is being added finds it in the list of accounts.) `name` is the owner's, as their mail is signed.
    pub async fn add_mail_account(
        &self,
        setup: MailSetup,
        name: String,
        password: String,
        settings: crate::limits::DownloadSettings,
    ) -> Result<MailAccountOutcome, CoreError> {
        let (lang, password) = (self.lang(), Secret::from(password));
        if password.is_empty() || password.len() > MOST_PASSWORD {
            return Ok(failed(lang, words("Type the password.")));
        }
        let server = |s: &MailServer| json!({"host": field(&s.host), "port": s.port, "security": security(s)});
        let params = json!({
            "email": field(&setup.email), "displayName": field(&name), "username": field(&setup.username), "auth": "password",
            "incoming": server(&setup.incoming), "outgoing": server(&setup.outgoing), "keepOffline": crate::settings::MOBILE_KEEP_OFFLINE,
        });
        let (form, email) = (params.clone(), field(&setup.email));
        let account = match self.call(move |s| if known(s, &email) { Ok(None) } else { planned(&form).map(Some) }).await {
            Ok(Some(account)) => account,
            Ok(None) => return Ok(failed(lang, ALREADY)),
            Err(CoreError::Failed { reason } | CoreError::BadRequest { reason }) => return Ok(MailAccountOutcome::Failed { reason }),
            Err(e) => return Err(e),
        };
        let asked = Asked::default();
        let _call_off = CallOff(asked.clone());
        match self.check_servers(account, password.clone(), asked.clone()).await.1 {
            Checked::Good => {}
            Checked::Refused(reason) => return Ok(MailAccountOutcome::PasswordRefused { reason }),
            Checked::Unclear(reason) | Checked::Failed(reason) => return Ok(MailAccountOutcome::Failed { reason }),
        }
        // One job on the session's thread: the account and its password, or neither.
        let sync = self.sync.clone();
        let added = self
            .call(move |s| {
                if known(s, params.get("email").and_then(Value::as_str).unwrap_or_default()) {
                    return Ok(failed(lang, ALREADY));
                }
                // (Cancelled before this began: nothing is added.)
                if !asked.done() {
                    return Err(CoreError::Cancelled);
                }
                s.all_or_nothing(|s| {
                    let id = s.run("account.add", &params).map_err(CoreError::from)?.get("id").and_then(Value::as_u64).ok_or(CoreError::Internal)?;
                    crate::limits::apply_to(s, id, settings).map_err(CoreError::from)?;
                    match sync.adopt_password(s, id, password) {
                        PasswordKept::Kept => Ok(MailAccountOutcome::Ready { account: id }),
                        PasswordKept::NotStored | PasswordKept::Refused => Err(CoreError::Failed { reason: lang.t(NOT_STORED).to_string() }),
                    }
                })
            })
            .await;
        match added {
            Err(CoreError::Failed { reason } | CoreError::BadRequest { reason }) => Ok(MailAccountOutcome::Failed { reason }),
            other => other,
        }
    }

    /// The password of `account` (one over IMAP that signs in with one) typed again: both servers
    /// are asked first, and only one they took replaces what was kept. One that the incoming server
    /// took is kept whatever the outgoing one says or doesn't: mail comes in, and only sending waits,
    /// with what that server said. Run `sync_now` after it.
    pub async fn enter_password(&self, account: u64, password: String) -> Result<MailAccountOutcome, CoreError> {
        let (lang, password) = (self.lang(), Secret::from(password));
        if password.is_empty() || password.len() > MOST_PASSWORD {
            return Ok(failed(lang, words("Type the password.")));
        }
        let before = self
            .call(move |s| {
                let found = s.mailbox.account(account).filter(|a| with_password(a));
                found.cloned().ok_or_else(|| CoreError::BadRequest { reason: "there is no such account".to_string() })
            })
            .await?;
        let asked = Asked::default();
        let _call_off = CallOff(asked.clone());
        // (With no incoming server, the outgoing one's word is all there is.)
        let took = before.incoming.is_some();
        let outgoing_no = match self.check_servers(before.clone(), password.clone(), asked.clone()).await {
            (_, Checked::Good) => None,
            (true, Checked::Refused(reason) | Checked::Unclear(reason)) if took => Some(format!("{}: {reason}", lang.t(words("Couldn't send mail")))),
            // (Not reached, or it asks for no password: it said nothing of this one, and sending finds out.)
            (true, Checked::Failed(_)) if took => None,
            (_, Checked::Refused(reason)) => return Ok(MailAccountOutcome::PasswordRefused { reason }),
            (_, Checked::Unclear(reason) | Checked::Failed(reason)) => return Ok(MailAccountOutcome::Failed { reason }),
        };
        let sync = self.sync.clone();
        self.call(move |s| {
            // (Removed, or given other servers, while they were asked: the password isn't for it.)
            let same = s.mailbox.account(account).is_some_and(|a| checked_as(&before, a));
            if !same {
                return Ok(failed(lang, words("The account can't be signed in now.")));
            }
            if !asked.done() {
                return Err(CoreError::Cancelled);
            }
            Ok(match sync.adopt_password(s, account, password) {
                PasswordKept::Kept => {
                    if let Some(said) = outgoing_no {
                        s.note_sign_in_no(account, true, &SignInNo { said, ask: false });
                    }
                    MailAccountOutcome::Ready { account }
                }
                PasswordKept::NotStored => failed(lang, NOT_STORED),
                PasswordKept::Refused => failed(lang, words("The account can't be signed in now.")),
            })
        })
        .await
    }
}

const NOT_STORED: &str = words("This phone's secure store couldn't keep the password, so nothing was kept.");

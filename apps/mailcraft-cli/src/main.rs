// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `mailcraft-cli`: MailCraft from the command line.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::fmt;
use std::io::{Read as _, Write};
use std::process::ExitCode;

use mailcraft_engine::Session;
use mailcraft_engine::cmd::from_file::Came;
use mailcraft_engine::store::seal::{MailboxId, MailboxKey, MailboxKeys};
use mailcraft_model::Mailbox;
use mailcraft_model::secret::Secret;
use mailcraft_model::sync::{GraphMailRequest, SendDone, SendOutcome};
use serde_json::{Value, json};
use zeroize::Zeroizing;

mod smtp_sending;

const USAGE: &str = "\
mailcraft-cli — MailCraft from the command line

USAGE:
  mailcraft-cli info <mailbox>                  accounts and counts (JSON)
  mailcraft-cli folders <mailbox>               the folder tree with counts (JSON)
  mailcraft-cli list <mailbox> [--folder FOLDER] [--query Q] [--limit N]
                                                messages, newest first (JSON); FOLDER is an id,
                                                a kind (inbox, sent, drafts, deleted, junk,
                                                archive, outbox) in any language of the mailbox,
                                                or a path such as Inbox/Projects
  mailcraft-cli show <mailbox> <id>             one message in full (JSON)
  mailcraft-cli import <mailbox> <file>... [--folder FOLDER]
                                                bring .eml, .mbox, .ics and .vcf files into a
                                                mailbox (made if it doesn't exist) and save it
  mailcraft-cli import-pst <mailbox> <file.pst> [--dry-run] [--under PATH]
                                                the mail, contacts, calendar, tasks, notes and
                                                journal of a .pst file;
                                                mail into a new folder named after the file on this
                                                computer (or under the local folder PATH),
                                                contacts into the computer's contacts, each marked
                                                as imported from the file; the
                                                file's password, when it has one, is read from
                                                MAILCRAFT_PST_PASSWORD. Prints the import report
                                                (JSON) and saves the mailbox (not with --dry-run);
                                                a second import skips what is already there
  mailcraft-cli export <mailbox> <out> [--folder FOLDER] [--id N]
                                                by extension: .mbox (a folder), .eml (message --id),
                                                .ics (the calendar), .vcf (the contacts),
                                                .mailcraft (everything, in one file; it fails when
                                                some of the mailbox can't be read: the copy is then
                                                written without it, but never over another file)
  mailcraft-cli convert <in> <out>              between .mailcraft, .eml, .mbox, .ics and .vcf
  mailcraft-cli run [--file F | --sample] --cmd 'id={json}' [--cmd ...] [--save OUT] [--print]
                                                run commands headlessly, then save; it stops at a
                                                copy (file.saveAs) that is not complete, with nothing
                                                after it run or saved
  mailcraft-cli sync <mailbox> [--account EMAIL] [--mine]
                                                Send/Receive with the account's mail server; the
                                                password is read from MAILCRAFT_PASSWORD. An account
                                                that signs in on its provider's page prints the
                                                page to open (application id: MAILCRAFT_MS_CLIENT_ID;
                                                an own provider's client secret:
                                                MAILCRAFT_CLIENT_SECRET), or takes a token from
                                                MAILCRAFT_ACCESS_TOKEN (for Microsoft, one for
                                                Graph: an Outlook.com account's Outbox waits
                                                then, as its mail goes only with a sign-in).
                                                A mailbox that has something waiting to be sent or
                                                changed on its server, or rules or Blocked Senders
                                                that would sort the mail that comes, is refused
                                                unless --mine says that all of it is yours: a file
                                                from somebody else would send their mail as you
  mailcraft-cli detect <address> [--offline]    the mail servers and sign-in an address usually
                                                takes; for a domain it doesn't know it asks the
                                                DNS who takes the domain's mail (only the domain
                                                is sent)
  mailcraft-cli commands [--json]               list every command
  mailcraft-cli parity [--markdown]             feature-catalog parity
  mailcraft-cli mcp [--connect HOST:PORT | --file F | --sample] [--files DIR] [--allow CLASS,...]
                                                MCP server on stdio (headless, or bridged to the app).
                                                Agents get only what the owner allows: files only
                                                inside --files DIR; sending, deleting permanently,
                                                accounts, the mailbox file and options are asked
                                                about in the app (bridged) or refused (headless),
                                                unless allowed with --allow send, delete, accounts,
                                                mailbox, settings or input (clicking and typing).
                                                Leaving or throwing away what the owner is writing
                                                or changing is asked about in the app every time
                                                (with input, the agent clicks as the owner does)
  mailcraft-cli --version

An encrypted mailbox opens with its recovery key, read from a file (or from standard input, `-`):
  --recovery-key-file FILE|-                    with any command that opens a mailbox; never the key
                                                itself on the command line. What `export`, `convert`
                                                and `--save` write to another file is not encrypted

  Experimental Zimbra: MAILCRAFT_ZIMBRA=1 enables account setup and pure
  request/apply commands for testing. CLI Send/Receive is not wired up yet.
";

/// The recovery key `--recovery-key-file` gave this run, for whichever mailbox it opens.
struct RecoveryKey(MailboxKey);

impl MailboxKeys for RecoveryKey {
    // (Whether it is this mailbox's is checked as it is unlocked.)
    fn key(&self, _: &MailboxId) -> Result<Option<MailboxKey>, String> {
        Ok(Some(self.0.clone()))
    }
}

/// Said once, before the command runs.
static RECOVERY_KEY: std::sync::OnceLock<std::sync::Arc<RecoveryKey>> = std::sync::OnceLock::new();

/// The longest file read for a recovery key.
const RECOVERY_KEY_BYTES: u64 = 4096;

/// Take `--recovery-key-file` out of `args`, and read the key it names.
fn take_recovery_key(args: &mut Vec<String>) -> Result<(), String> {
    const OPTION: &str = "--recovery-key-file";
    let Some(at) = args.iter().position(|a| a == OPTION) else { return Ok(()) };
    let from = args.get(at + 1).cloned().ok_or_else(|| format!("{OPTION} needs a file, or - for standard input"))?;
    if args.first().is_some_and(|c| c == "mcp") && from == "-" {
        return Err(format!("mcp: {OPTION} needs a file: standard input is the agent's"));
    }
    args.drain(at..at + 2);
    if args.iter().any(|a| a == OPTION) {
        return Err(format!("{OPTION} is given twice"));
    }
    let mut text = Zeroizing::new(String::new());
    let read = match from.as_str() {
        "-" => std::io::stdin().lock().take(RECOVERY_KEY_BYTES).read_to_string(&mut text),
        file => std::fs::File::open(file).and_then(|f| f.take(RECOVERY_KEY_BYTES).read_to_string(&mut text)),
    };
    // (Nothing of what was read is said: it may be most of a key.)
    read.map_err(|e| format!("{OPTION} {from}: {e}"))?;
    let key = MailboxKey::from_recovery(&text).map_err(|e| format!("{OPTION} {from}: {e}"))?;
    let _ = RECOVERY_KEY.set(std::sync::Arc::new(RecoveryKey(key)));
    Ok(())
}

/// Unlock the mailbox at `path`, when it is an encrypted one, with the recovery key given.
fn unlock(path: &std::path::Path) -> Result<(), String> {
    if !mailcraft_engine::store::is_locked(path) {
        return Ok(());
    }
    let Some(key) = RECOVERY_KEY.get() else {
        return Err(format!("{} is encrypted: give its recovery key with --recovery-key-file FILE (or - for standard input)", path.display()));
    };
    mailcraft_engine::store::unlock_with(path, key.as_ref()).map_err(|e| format!("{}: {e}", path.display()))
}

/// A session on the mailbox file at `path`: one self-contained file, or a mailbox as the app
/// keeps it, with its messages' content in the folder `<file>.blobs` beside it. What came with one
/// this installation didn't write last is held (`cmd::from_file::hold`).
fn open(path: &str) -> Result<Session, String> {
    open_as(path, false).map(|(s, _)| s)
}

/// [`open`], and what was held; nothing is when its owner says that all of it is theirs (`mine`).
fn open_as(path: &str, mine: bool) -> Result<(Session, Came), String> {
    unlock(std::path::Path::new(path))?;
    let mut opened = mailcraft_engine::store::open(std::path::Path::new(path))?;
    let came = if mine { Came::default() } else { opened.hold(std::path::Path::new(path)) };
    // Whatever of it couldn't be read: damaged saves left out, missing content.
    if let Some(notice) = opened.notice() {
        eprintln!("warning: {path}: {notice}");
    }
    let mut s = trusting(Session::new(opened.mailbox));
    s.path = Some(path.into());
    // The steps every opening takes (#793): mail put back empty is fetched again before a
    // command can move it.
    mailcraft_engine::cmd::file::after_opening(&mut s);
    Ok((s, came))
}

/// Like [`open`], but a file that doesn't exist yet starts an empty mailbox there.
fn open_or_new(path: &str) -> Result<Session, String> {
    if std::path::Path::new(path).exists() {
        return open(path);
    }
    if mailcraft_engine::store::convert::in_sealed_place(std::path::Path::new(path)) {
        return Err(format!("{path}: {}", mailcraft_engine::store::convert::PLAIN_HERE));
    }
    if let Some(to) = mailcraft_engine::store::leads_nowhere(std::path::Path::new(path)) {
        return Err(format!("{path}: its name leads to {}, where nothing is; no mailbox was begun there", to.display()));
    }
    let mut s = trusting(Session::new(Mailbox::with_local_account("", "")));
    s.path = Some(path.into());
    mailcraft_engine::store::begin_at(std::path::Path::new(path));
    Ok(s)
}

/// The lock the window takes on a mailbox file (#517): held by what is returned, for as long as
/// it lives. A file another MailCraft or MCP server holds is refused (#2184).
fn hold(path: &str) -> Result<Option<mailcraft_engine::mailbox_lock::Lock>, String> {
    mailcraft_engine::mailbox_lock::lock(std::path::Path::new(path)).map_err(|_| {
        format!("{path} is open in MailCraft or in another MCP server. To share it, start the app with `mailcraft --control <port>` and use `mailcraft-cli mcp --connect 127.0.0.1:<port>`")
    })
}

/// The locks a command holds, one per mailbox file it writes (#2432): each taken before the first
/// write, and two names of one file share one (a second lock of the same file would be refused).
#[derive(Default)]
struct Held(Vec<(std::path::PathBuf, Option<mailcraft_engine::mailbox_lock::Lock>)>);

impl Held {
    /// Hold the lock of the mailbox file `path`, unless it is held already.
    fn take(&mut self, path: &str) -> Result<(), String> {
        let lock = mailcraft_engine::mailbox_lock::lock_path(std::path::Path::new(path));
        if !self.0.iter().any(|(k, _)| *k == Self::key(&lock)) {
            let file = hold(path)?;
            // (Found again now that the lock file is there.)
            self.0.push((Self::key(&lock), file));
        }
        Ok(())
    }

    /// The lock file `lock` spelled one way, whatever way the path spells it: once it is there,
    /// as the system spells it (in a folder whose names ignore case, `A.mailcraft.lock` and
    /// `a.mailcraft.lock` are one file), else the folder it goes in.
    fn key(lock: &std::path::Path) -> std::path::PathBuf {
        if let Ok(key) = std::fs::canonicalize(lock) {
            return key;
        }
        let dir = lock.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        match (std::fs::canonicalize(dir), lock.file_name()) {
            (Ok(dir), Some(name)) => dir.join(name),
            _ => lock.to_path_buf(),
        }
    }
}

/// The mailbox files `run`'s commands write, in turn, `opened` the file it opened (#2432):
/// `file.save` and `file.saveAs` write the file they name, and `file.save` without one the file the
/// mailbox is open from at that point, which `file.open`, `file.new` and saving to a named file
/// change (as `cmd::file` changes `Session::path`). An import of an mbox file, or of a folder of
/// them, writes their content beside that file too, before any save (#3366): so may any import by a
/// path, as what the file is can change before it is read.
fn written_by(opened: Option<&str>, cmds: &[(String, Value)]) -> Vec<String> {
    let mut at = opened.map(str::to_string);
    let mut written = Vec::new();
    for (id, params) in cmds {
        let named = params.get("path").and_then(Value::as_str).map(str::to_string);
        match id.as_str() {
            "file.open" => at = if params.get("data").is_some() { None } else { named },
            "file.new" => at = None,
            "file.save" => {
                if let Some(path) = named.or_else(|| at.clone()) {
                    written.push(path.clone());
                    at = Some(path);
                }
            }
            "file.saveAs" => {
                if let Some(path) = named {
                    written.push(path.clone());
                    at.get_or_insert(path);
                }
            }
            "file.import" if named.is_some() => written.extend(at.clone()),
            "file.importFolderTree" if named.is_some() && params.get("dryRun").and_then(Value::as_bool) != Some(true) => written.extend(at.clone()),
            _ => {}
        }
    }
    written
}

/// An error, for the error stream and the exit status, when something was `left` out.
fn all_there(left: Vec<String>) -> Result<(), Failure> {
    if left.is_empty() { Ok(()) } else { Err(Failure::Error(left.join("\n"))) }
}

/// What to say, as an error ([`all_there`]), when the copy `file.saveAs` wrote (its answer
/// `r`) is without something of the mailbox: nothing else tells it from a whole one, and nobody
/// reads what a scheduled copy says.
fn whole_copy(id: &str, r: &Value) -> Option<String> {
    let n = |k: &str| r.get(k).and_then(Value::as_u64).filter(|_| id == "file.saveAs").unwrap_or(0);
    let held = match n("held") {
        0 => String::new(),
        1 => "; 1 message still to be sent or uploaded is held back in it".to_string(),
        n => format!("; {n} messages still to be sent or uploaded are held back in it"),
    };
    match n("unavailable") {
        0 => None,
        1 => Some(format!("the copy is not complete: 1 file of the mailbox couldn't be read{held}")),
        n => Some(format!("the copy is not complete: {n} files of the mailbox couldn't be read{held}")),
    }
}

/// Says it when the mailbox file `file.save` wrote (its answer `r`) still has mail that was removed.
fn say_stays(r: &Value) {
    if let Some(why) = r.get("removedMailStays").and_then(Value::as_str) {
        eprintln!("mail that was removed can still be read in the mailbox file, which couldn't be written without it: {why}");
    }
}

fn sample() -> Session {
    let now = mailcraft_time::now();
    trusting(Session::new(mailcraft_engine::sample::mailbox(now, mailcraft_time::local_offset_minutes(now))))
}

/// `s` with the certification authorities this computer trusts for mail (#30), as the window
/// has them: a Digital signature is checked here as there.
fn trusting(mut s: Session) -> Session {
    s.set_trust_anchors(mailcraft_net::system_trust_anchors());
    s.zimbra = zimbra_switch();
    // The CLI is a script: a reply or forward it starts keeps that on the draft (#1584).
    s.scripted = true;
    s.mailbox_keys = RECOVERY_KEY.get().map(|key| key.clone() as _);
    s
}

/// Zimbra account setup and pure request/apply commands: `MAILCRAFT_ZIMBRA=1`, for testing.
/// Read here by the host, never from a command's params; CLI Send/Receive needs a host runner.
fn zimbra_switch() -> bool {
    std::env::var("MAILCRAFT_ZIMBRA").is_ok_and(|value| value.trim() == "1")
}

/// Every `--allow` value, split at commas: what the owner lets an agent do without asking.
fn allow_classes(args: &[String]) -> Result<Vec<mailcraft_mcp::Class>, String> {
    let mut out = Vec::new();
    for (i, a) in args.iter().enumerate() {
        if a != "--allow" {
            continue;
        }
        for name in args.get(i + 1).map(String::as_str).unwrap_or("").split(',').filter(|n| !n.trim().is_empty()) {
            let names: Vec<&str> = mailcraft_mcp::Class::ALL.iter().map(|c| c.as_str()).collect();
            let c = mailcraft_mcp::Class::parse(name).ok_or_else(|| format!("mcp: --allow {name}: not one of {}", names.join(", ")))?;
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    Ok(out)
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

#[derive(Clone, Copy)]
struct OptionSpec {
    name: &'static str,
    takes_value: bool,
}

const fn flag(name: &'static str) -> OptionSpec {
    OptionSpec { name, takes_value: false }
}

const fn value(name: &'static str) -> OptionSpec {
    OptionSpec { name, takes_value: true }
}

/// Check the options and return the positional arguments (everything that isn't an option or an
/// option's value).
fn positionals(command: &str, args: &[String], specs: &[OptionSpec]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if let Some(name) = arg.strip_prefix("--") {
            let Some(spec) = specs.iter().find(|spec| spec.name == arg) else {
                return Err(format!("{command}: unknown option --{name}"));
            };
            if spec.takes_value {
                if args.get(i + 1).is_none() {
                    return Err(format!("{command}: --{name} needs a value"));
                }
                i += 1;
            }
        } else {
            out.push(arg.clone());
        }
        i += 1;
    }
    Ok(out)
}

/// Why a CLI run stopped early.
#[derive(Debug, PartialEq)]
enum Failure {
    /// A real error, reported on stderr with a failing exit status.
    Error(String),
    /// Whoever read stdout closed it (`mailcraft-cli commands --json | head`): there is nobody left
    /// to write to, so stop quietly and exit 0 like other command-line tools.
    StdoutClosed,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Error(e) => f.write_str(e),
            Failure::StdoutClosed => f.write_str("stdout closed"),
        }
    }
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Failure::Error(e)
    }
}

impl From<&str> for Failure {
    fn from(e: &str) -> Self {
        Failure::Error(e.into())
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::BrokenPipe { Failure::StdoutClosed } else { Failure::Error(e.to_string()) }
    }
}

impl From<mailcraft_engine::CmdError> for Failure {
    fn from(e: mailcraft_engine::CmdError) -> Self {
        Failure::Error(e.to_string())
    }
}

/// Write to stdout through one locked handle and flush. Unlike `println!`, a closed stdout comes
/// back as an error (`Failure::StdoutClosed`) instead of a panic.
fn write_stdout(write: impl FnOnce(&mut std::io::StdoutLock<'static>) -> std::io::Result<()>) -> Result<(), Failure> {
    let mut out = std::io::stdout().lock();
    write(&mut out)?;
    out.flush()?;
    Ok(())
}

/// What `sync` says when the owner signed in on the provider's page as somebody other than the
/// account (#103): nothing of that sign-in is used. (It names nobody: this is printed.)
/// Why a sign-in at an own identity provider whose client has a secret doesn't start: the command
/// line takes the secret from the environment only.
const CLIENT_SECRET_NEEDED: &str = "sync: this account's identity provider wants its client secret: set MAILCRAFT_CLIENT_SECRET to it";

/// The client secret `sync` gives an own identity provider: `MAILCRAFT_CLIENT_SECRET`
/// (`from_env`), only for an account whose client has one. A variable set for one account never
/// goes to the token address another file names (#1844 review).
fn client_secret(oauth: &mailcraft_model::OAuth, from_env: Option<String>) -> Result<String, &'static str> {
    if !oauth.has_secret {
        return Ok(String::new());
    }
    from_env.filter(|secret| !secret.is_empty()).ok_or(CLIENT_SECRET_NEEDED)
}

const SOMEONE_ELSE: &str = "sync: you signed in as somebody other than this account; sign in again with the account's own address";

/// How long `list --query` reads bodies before it says what it left: a run nobody waits on.
const CLI_SEARCH_TIME: std::time::Duration = std::time::Duration::from_secs(300);

/// Before `sync` asks anything of a server: what waits in the Outbox that can't go (a message kept
/// Encrypted, one whose send got no answer) is held with why, as every run of the window's does
/// (#30 part 7).
fn hold_before_sync(s: &mut Session, account: mailcraft_model::Id) {
    if let Some(said) = s.send_hold_unanswered(account) {
        eprintln!("sync: {said}");
    }
}

/// Without `--mine` nobody said that what came with a mailbox file somebody else wrote is theirs
/// (`came`, held as it was read): `sync` refuses one that would send mail, change what its server
/// keeps or sort the mail that comes. What the owner has been asked about before and is held goes on
/// being held, and is no reason to refuse.
fn refuse_what_came_with(came: Came) -> Result<(), String> {
    if came == Came::default() {
        return Ok(());
    }
    let rules = if came.rules { ", and rules or Safe and Blocked Senders that sort arriving mail" } else { "" };
    Err(format!(
        "sync: this mailbox was last written somewhere else, or is an earlier copy of one saved here, and has {} message(s) waiting to be sent and {} change(s) waiting for its server{rules}. \
         If all of it is yours, run this again with --mine; if the file came from somebody else, open it in MailCraft to see what it holds",
        came.mail, came.changes
    ))
}

/// The tokens a run of `sync` through Microsoft Graph goes with.
struct GraphTokens {
    /// For the folders, the changes and the drafts.
    mail: Secret,
    /// For the contacts (#1917): the one given, or one of their own from the sign-in.
    contacts: Option<Secret>,
    /// The sign-in doesn't cover changing contacts.
    contacts_consent: bool,
    /// The way a personal account's mail goes (#2856), when something waits to go that way; or why
    /// there is none this run, and it waits.
    smtp: Result<Option<mailcraft_net::graph::SmtpRoute>, String>,
}

/// `sync` for an account kept in step through Microsoft Graph: the folder changes made here go
/// up and the folders are listed. The token for Graph is taken from `MAILCRAFT_ACCESS_TOKEN`, or
/// the owner signs in on Microsoft's page (for Graph, with `Mail.ReadWrite`).
fn sync_graph(s: &mut Session, account: mailcraft_model::Id, path: &str) -> Result<(), Failure> {
    let request = graph_request(s, account)?;
    let tokens = match std::env::var("MAILCRAFT_ACCESS_TOKEN") {
        Ok(token) => given_token(&request, token.into()),
        Err(_) => graph_sign_in(s, account, &request)?,
    };
    run_graph(s, account, path, request, tokens)
}

/// What the run of `account` does. How each message goes over SMTP is noted with it, so that one that
/// went is kept in Sent Items (#2952).
fn graph_request(s: &mut Session, account: mailcraft_model::Id) -> Result<GraphMailRequest, Failure> {
    hold_before_sync(s, account);
    Ok(mailcraft_engine::cmd::graph_mail::graph_mail_request_noted(s, account)?)
}

/// The run with the one token that was handed in: it is for Graph, so a personal account's mail,
/// which takes one for Microsoft's SMTP server, waits (#2856).
fn given_token(request: &GraphMailRequest, token: Secret) -> GraphTokens {
    let smtp = if smtp_sending::goes_by_smtp(request) { Err(smtp_sending::GIVEN_TOKEN.to_string()) } else { Ok(None) };
    GraphTokens { contacts: Some(token.clone()), mail: token, contacts_consent: false, smtp }
}

/// The tokens of a sign-in on Microsoft's page, whose address is printed for a browser.
fn graph_sign_in(s: &mut Session, account: mailcraft_model::Id, request: &GraphMailRequest) -> Result<GraphTokens, Failure> {
    // A shared mailbox is read with the sign-in of the account it is opened through (#70).
    let signer = s.mailbox.owner_of(account).map_or(account, |owner| owner.id);
    let signer = s.mailbox.account(signer).cloned().unwrap_or_default();
    let hint = signer.email.clone();
    let mut oauth = signer.oauth.clone().unwrap_or_default();
    if oauth.client_id.is_empty() {
        let built_in = option_env!("MAILCRAFT_MS_CLIENT_ID").unwrap_or_default().to_string();
        oauth.client_id = std::env::var("MAILCRAFT_MS_CLIENT_ID").unwrap_or(built_in);
    }
    let open = |url: &str| eprintln!("sync: open this page in a browser to sign in:\n{url}");
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let resource = mailcraft_net::oauth::Resource::GraphMail;
    let signed = mailcraft_net::oauth::sign_in_for(&oauth, &hint, &open, &cancel, resource).map_err(|e| format!("sync: {e}"))?;
    // (Whoever signs in has to be the account that reads it: a shared mailbox's owner. Nothing
    // of somebody else's sign-in is used, not even to renew it.)
    if signed.someone_else(&hint, &signer.username) {
        return Err(SOMEONE_ELSE.to_string().into());
    }
    // A shared mailbox's token is asked for with what reading it takes, and sending from it
    // when something waits in its Outbox (a sign-in's page asks for both with the rest).
    if request.shared {
        let renewed = if request.sends.is_empty() {
            mailcraft_net::oauth::refresh_graph_shared(&oauth, &signed.refresh)
        } else {
            mailcraft_net::oauth::refresh_graph_shared_send(&oauth, &signed.refresh)
        };
        let renewed = renewed.map_err(|e| format!("sync: the sign-in doesn't cover this shared mailbox ({e})"))?;
        return Ok(GraphTokens { mail: renewed.tokens.access, contacts: None, contacts_consent: false, smtp: Ok(None) });
    }
    // A personal account's mail goes over SMTP, with a token of its own (#2856). (Before the
    // contacts': the page that may be needed for it settles theirs too.)
    let mut refresh = signed.refresh.clone();
    let smtp = if smtp_sending::goes_by_smtp(request) {
        let ask = |oauth: &mailcraft_model::OAuth| {
            eprintln!("sync: this sign-in doesn't let MailCraft send mail through Outlook.com's mail server yet");
            mailcraft_net::oauth::sign_in_for_sync(oauth, &hint, true, &open, &cancel).map_err(smtp_sending::refusal)
        };
        smtp_sending::route(&signer, &oauth, &mut refresh, &mailcraft_net::oauth::refresh_smtp, &ask).map(Some)
    } else {
        Ok(None)
    };
    // (Shared mailboxes' contacts, or folders a person shared, take the shared permission.)
    let shared =
        !s.mailbox.shared_mailboxes(account).is_empty() || s.mailbox.contact_folders.iter().any(|f| f.account == account && !f.owner.is_own());
    let (mut contacts, mut contacts_consent) = (None, false);
    match mailcraft_net::oauth::refresh_graph_contacts(&oauth, &refresh, shared, resource) {
        Ok(renewed) => {
            // (A sign-in just now that may change them: what was held for it goes.)
            mailcraft_engine::cmd::contacts_remote::retry_contact_changes(s, account);
            contacts = Some(renewed.tokens.access);
        }
        Err(e) => {
            contacts_consent = e.is_consent_needed();
            eprintln!("sync: contact changes wait: no token for changing contacts ({e})");
        }
    }
    Ok(GraphTokens { mail: signed.access, contacts, contacts_consent, smtp })
}

/// What `sync` says when the run left mail held in the Outbox: refused, or perhaps sent. (How many,
/// and nothing of the messages: which and why is in the answer, under `errors`.)
fn held_line(sent: &[SendDone]) -> Option<String> {
    let held = sent.iter().filter(|done| matches!(done.outcome, SendOutcome::Held { .. })).count();
    let said = match held {
        0 => return None,
        1 => "1 message wasn't sent, or may have been, and is".to_string(),
        n => format!("{n} messages weren't sent, or may have been, and are"),
    };
    Some(format!("{said} held in the Outbox; the answer's \"errors\" say why"))
}

/// The run itself, with its tokens: what waits here goes up, what came of it is taken in, and the
/// mailbox is saved.
fn run_graph(s: &mut Session, account: mailcraft_model::Id, path: &str, mut request: GraphMailRequest, tokens: GraphTokens) -> Result<(), Failure> {
    let mut failed = false;
    let smtp = tokens.smtp.unwrap_or_else(|why| {
        // (Said here: the run isn't offered it, and nothing of it goes through Graph instead.)
        eprintln!("sync: {why}");
        request.sends.clear();
        failed = true;
        None
    });
    // What it sends is marked so, on disk, before it leaves (AU3-26): should this run stop before
    // its answer is saved, the next one holds it as one that may have gone, never sends it twice.
    let going: Vec<_> = request.sends.iter().map(|up| up.message).collect();
    if s.send_marking(account, &going).is_some() {
        s.run("file.save", &json!({"path": path}))?;
    }
    let result = mailcraft_net::graph::sync_folders_routed(&tokens.mail, smtp.as_ref(), &request);
    failed |= !result.errors.is_empty();
    for e in &result.errors {
        eprintln!("sync: {e}");
    }
    // (A message refused for good is no error of the run's own, but it didn't go: #3268 review.)
    if let Some(held) = held_line(&result.sent) {
        eprintln!("sync: {held}");
        failed = true;
    }
    let applied = mailcraft_engine::cmd::graph_mail::apply_graph_mail(s, result)?;
    s.send_run_answered(account);
    let contacts = !request.shared && s.mailbox.account(account).is_some_and(mailcraft_model::Account::keeps_contacts);
    let contacts_failed = if contacts {
        if tokens.contacts_consent {
            mailcraft_engine::cmd::contacts_remote::wait_for_permission(s, account);
        }
        // (An error is said, and what was taken in is still saved: a change the server took isn't
        // sent again.)
        sync_contacts(s, account, tokens.contacts.as_deref(), &tokens.mail).unwrap_or_else(|e| {
            eprintln!("sync: {e}");
            true
        })
    } else {
        false
    };
    say_stays(&s.run("file.save", &json!({"path": path}))?);
    print_json(&applied)?;
    if failed || contacts_failed { Err(Failure::Error("sync: finished with errors".into())) } else { Ok(()) }
}

/// The account's contacts both ways (#1917): what waits told to the server, then every folder
/// read (its own, its subfolders and its shared mailboxes'). Without a token that may change
/// them (`write`), nothing goes up and only its own folders are read, with `read`. True when
/// something went wrong or waits.
fn sync_contacts(s: &mut Session, account: mailcraft_model::Id, write: Option<&str>, read: &str) -> Result<bool, Failure> {
    let mut waiting = false;
    if let Some(token) = write {
        // Batch after batch while they go through (a queue is at most so many batches).
        let most = mailcraft_model::contact_sync::MAX_CONTACT_CHANGES / mailcraft_model::contact_sync::MAX_CONTACT_OPS + 1;
        for _ in 0..most {
            let upload: mailcraft_model::contact_sync::ContactsUpload =
                serde_json::from_value(s.run("sync.contactChanges", &json!({"account": account}))?).map_err(|e| format!("sync: {e}"))?;
            if upload.ops.is_empty() {
                break;
            }
            let uploaded = mailcraft_net::graph::push_contacts(token, &upload);
            let applied = s.run("sync.applyContactChanges", &json!({"result": uploaded}))?;
            for line in applied["messages"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                eprintln!("sync: {line}");
            }
            let count = |name: &str| applied[name].as_u64().unwrap_or(0);
            // Refused for good, or not taken: said, and the run ends with errors.
            waiting |= count("refused") + count("denied") > 0;
            if count("failed") > 0 || uploaded.token_refused {
                waiting = true;
                break;
            }
        }
    } else {
        waiting = s.mailbox.contact_changes.iter().any(|c| c.account == account);
    }
    let mut folders: Vec<_> = s.mailbox.contact_folders.iter().filter(|f| f.account == account).cloned().collect();
    let mailboxes: Vec<String> = match write {
        Some(_) => s.mailbox.shared_mailboxes(account).iter().map(|a| a.email.trim().to_string()).filter(|a| !a.is_empty()).collect(),
        None => {
            folders.retain(|f| f.owner.is_own());
            Vec::new()
        }
    };
    let read = mailcraft_net::graph::read_contacts(write.unwrap_or(read), &folders, &mailboxes);
    let email = s.mailbox.account(account).map(|a| a.email.clone()).unwrap_or_default();
    for download in read.downloads {
        let download = mailcraft_model::remote::ContactsDownload { account, email: email.clone(), ..download };
        s.run("sync.applyContacts", &json!({"download": download}))?;
    }
    for e in &read.errors {
        eprintln!("sync: {e}");
    }
    Ok(waiting || read.token_refused || !read.errors.is_empty())
}

fn print_json(v: &Value) -> Result<(), Failure> {
    let text = serde_json::to_string_pretty(v).unwrap_or_default();
    write_stdout(|o| writeln!(o, "{text}"))
}

/// `id` or `id={json}` from a `--cmd` value.
fn parse_cmd(text: &str) -> Result<(String, Value), String> {
    match text.split_once('=') {
        Some((id, params)) => {
            let v: Value = serde_json::from_str(params).map_err(|e| format!("--cmd {id}: the parameters aren't JSON ({e})"))?;
            Ok((id.trim().to_string(), v))
        }
        None => Ok((text.trim().to_string(), json!({}))),
    }
}

/// Go to the folder `--folder` names, when given: an id, a standard folder's kind (`sent`,
/// `inbox`…) in any language of the mailbox, or a path such as `Inbox/Projects` (#1200).
fn go_to_folder(s: &mut Session, args: &[String]) -> Result<(), Failure> {
    if let Some(folder) = arg_value(args, "--folder") {
        s.run("folder.select", &json!({"folder": folder}))?;
    }
    Ok(())
}

/// The export command for an output file, by its extension.
fn export_command(out: &str, id: Option<u64>) -> Result<(&'static str, Value), String> {
    let ext = out.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    Ok(match ext.as_str() {
        "mailcraft" | "json" => ("file.saveAs", json!({"path": out})),
        "mbox" | "mbx" => ("file.exportFolder", json!({"path": out})),
        "eml" => match id {
            Some(id) => ("file.exportMessage", json!({"path": out, "id": id})),
            None => return Err(format!("{out}: which message? pass --id N (see `mailcraft-cli list`)")),
        },
        "ics" | "ical" => ("file.exportCalendar", json!({"path": out})),
        "vcf" | "vcard" => ("file.exportContacts", json!({"path": out})),
        _ => return Err(format!("{out}: don't know that format (use .mailcraft, .mbox, .eml, .ics or .vcf)")),
    })
}

/// What of a file of mail `file.import` (its answer `r`) left out though it isn't here: said, and
/// the exit code says so too, as a script may delete the file next (#3366).
fn left_out(r: &Value) -> Option<String> {
    let n = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
    let mut why = Vec::new();
    match n("notRead") {
        0 => {}
        rest => why.push(format!(
            "{rest} more message(s) than one import takes (importing the file again may bring in more; mail with no Message-ID or date comes in twice)"
        )),
    }
    match n("tooLarge") {
        0 => {}
        large => why.push(format!("{large} message(s) over {} MB left out", mailcraft_engine::io::MAX_FILE >> 20)),
    }
    match n("noRoom") {
        0 => {}
        sealed => why.push(format!("{sealed} encrypted message(s) left out: the mailbox has no room for them")),
    }
    (!why.is_empty()).then(|| format!("not all of it was imported: {}", why.join("; ")))
}

/// Say how many signed messages an import (its answer `r`) brought in without what a check of their
/// signature needs: nothing is lost of what they say, so it is no failure.
fn say_unchecked(r: &Value) {
    if let Some(n) = r.get("unchecked").and_then(Value::as_u64).filter(|n| *n > 0) {
        eprintln!("the signature of {n} message(s) can't be checked: the mailbox has no room for what that takes");
    }
}

/// The same for `file.importFolderTree` (#3368): a tree that was not all taken in (a file over a
/// cap, a cap on the messages, a file that couldn't be read) says `stopped`; a look (`dryRun`)
/// changes nothing and is no failure.
fn tree_left_out(r: &Value) -> Option<String> {
    if r.get("dryRun").and_then(Value::as_bool) == Some(true) || r.get("stopped").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let notes: Vec<&str> = r.get("notes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    Some(format!("not all of the folder was imported: {}", notes.join("; ")))
}

fn run(args: &[String]) -> Result<(), Failure> {
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();
    let missing = || Failure::Error(format!("missing argument\n\n{USAGE}"));
    match cmd {
        "info" => {
            let pos = positionals("info", &rest, &[])?;
            let mut s = open(pos.first().ok_or_else(missing)?)?;
            print_json(&s.run("file.info", &json!({}))?)
        }
        "folders" => {
            let pos = positionals("folders", &rest, &[])?;
            let mut s = open(pos.first().ok_or_else(missing)?)?;
            print_json(&s.run("folder.list", &json!({}))?)
        }
        "list" => {
            let pos = positionals("list", &rest, &[value("--folder"), value("--query"), value("--limit")])?;
            let mut s = open(pos.first().ok_or_else(missing)?)?;
            // Nobody waits on a window here: a search reads for as long as it takes, up to a
            // generous bound, and says what it left (`unsearched`).
            s.search_time = CLI_SEARCH_TIME;
            s.search_work = u64::MAX;
            go_to_folder(&mut s, &rest)?;
            if let Some(q) = arg_value(&rest, "--query") {
                s.run("view.search", &json!({"query": q}))?;
            }
            let limit = match arg_value(&rest, "--limit") {
                Some(n) => n.parse::<u64>().map_err(|_| "list: --limit takes a number")?,
                None => 200,
            };
            let listed = s.run("mail.list", &json!({"limit": limit}))?;
            let unsearched = listed.get("unsearched").and_then(Value::as_u64).unwrap_or(0);
            if unsearched > 0 {
                if unsearched == 1 {
                    eprintln!("1 message wasn't searched: there wasn't time to read it");
                } else {
                    eprintln!("{unsearched} messages weren't searched: there wasn't time to read them");
                }
            }
            print_json(&listed)
        }
        "show" => {
            let pos = positionals("show", &rest, &[])?;
            let mut s = open(pos.first().ok_or_else(missing)?)?;
            let id: u64 = pos.get(1).ok_or_else(missing)?.parse().map_err(|_| "show: the message id is a number")?;
            print_json(&s.run("mail.get", &json!({"id": id}))?)
        }
        "import" => {
            let pos = positionals("import", &rest, &[value("--folder")])?;
            let mailbox = pos.first().ok_or_else(missing)?;
            if pos.len() < 2 {
                return Err(missing());
            }
            // Saved over at the end: held from before it is read, as the window holds it (#2432).
            let _held = hold(mailbox)?;
            let mut s = open_or_new(mailbox)?;
            go_to_folder(&mut s, &rest)?;
            // (A large mbox writes content beside the mailbox before the save: into a mailbox file
            // that isn't there yet and doesn't come to be, it leaves nothing behind.)
            let new_file = mailcraft_engine::store::nothing_at(std::path::Path::new(mailbox));
            let mut import = || -> Result<Vec<String>, String> {
                let mut left = Vec::new();
                for file in pos.iter().skip(1) {
                    let r = s.run("file.import", &json!({"path": file})).map_err(|e| format!("{file}: {e}"))?;
                    eprintln!("{file}: {r}");
                    say_unchecked(&r);
                    left.extend(left_out(&r).map(|why| format!("{file}: {why}")));
                }
                say_stays(&s.run("file.save", &json!({"path": mailbox})).map_err(|e| e.to_string())?);
                Ok(left)
            };
            let left = import().inspect_err(|_| {
                if new_file {
                    mailcraft_engine::store::remove_unwritten(std::path::Path::new(mailbox));
                }
            })?;
            eprintln!("wrote {mailbox}");
            if left.is_empty() { Ok(()) } else { Err(Failure::Error(left.join("\n"))) }
        }
        "import-pst" => {
            let pos = positionals("import-pst", &rest, &[flag("--dry-run"), value("--under")])?;
            let (mailbox, file) = (pos.first().ok_or_else(missing)?, pos.get(1).ok_or_else(missing)?);
            let dry = rest.iter().any(|a| a == "--dry-run");
            // Saved over at the end, unless only counted (#2432).
            let _held = if dry { None } else { hold(mailbox)? };
            let mut s = open_or_new(mailbox)?;
            let mut params = json!({});
            if let Some(under) = arg_value(&rest, "--under") {
                s.run("folder.select", &json!({"path": under}))?;
                params["places"] = json!({"mail": s.view.folder});
            }
            // The file's password from the environment, never the command line.
            let password = std::env::var("MAILCRAFT_PST_PASSWORD").ok();
            // A batch at a time, as the window does (#815): attachments go to the mailbox's
            // content folder as they are read, so a large file doesn't fill the memory.
            // An import into a mailbox that isn't there yet, and doesn't end in a saved one,
            // leaves no content folder behind.
            let new_file = mailcraft_engine::store::nothing_at(std::path::Path::new(mailbox));
            let undo = |e: String| {
                if new_file {
                    mailcraft_engine::store::remove_unwritten(std::path::Path::new(mailbox));
                }
                e
            };
            let report = mailcraft_engine::import_pst::run_staged(&mut s, file, password, dry, &params).map_err(|e| undo(format!("{file}: {e}")))?;
            // (The import is kept, or its content taken away, whether or not the report could be
            // written out: a closed pipe doesn't skip the save.)
            let printed = print_json(&report);
            if !dry {
                say_stays(&s.run("file.save", &json!({"path": mailbox})).map_err(|e| undo(e.to_string()))?);
                eprintln!("wrote {mailbox}");
            }
            printed?;
            Ok(())
        }
        "export" => {
            let pos = positionals("export", &rest, &[value("--folder"), value("--id")])?;
            let mut s = open(pos.first().ok_or_else(missing)?)?;
            let out = pos.get(1).ok_or_else(missing)?;
            go_to_folder(&mut s, &rest)?;
            let id = match arg_value(&rest, "--id") {
                Some(n) => Some(n.parse::<u64>().map_err(|_| "export: --id takes a number")?),
                None => None,
            };
            let (command, params) = export_command(out, id)?;
            let r = s.run(command, &params)?;
            eprintln!("wrote {out}");
            all_there(whole_copy(command, &r).into_iter().collect())
        }
        "convert" => {
            let pos = positionals("convert", &rest, &[])?;
            let (input, out) = (pos.first().ok_or_else(missing)?, pos.get(1).ok_or_else(missing)?);
            let mut left = None;
            // A mailbox opens; anything else is imported into an empty one.
            let mut s = match mailcraft_engine::io::Format::from_extension(input) {
                Some(mailcraft_engine::io::Format::Mailbox) => open(input)?,
                _ => {
                    let mut s = trusting(Session::new(Mailbox::with_local_account("", "")));
                    let read = s.run("file.import", &json!({"path": input})).map_err(|e| format!("{input}: {e}"))?;
                    // (What of it isn't kept whole: a rule that a repeating event has, say.)
                    for line in read.get("messages").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                        eprintln!("{line}");
                    }
                    say_unchecked(&read);
                    left = left_out(&read);
                    s
                }
            };
            // One message converts as itself; the rest by what the output holds.
            let only = if s.mailbox.messages.len() == 1 { s.mailbox.messages.keys().next().copied() } else { None };
            let (command, params) = export_command(out, only)?;
            let r = s.run(command, &params)?;
            eprintln!("wrote {out}");
            all_there(left.map(|why| format!("{input}: {why}")).into_iter().chain(whole_copy(command, &r)).collect())
        }
        "run" => {
            positionals("run", &rest, &[value("--file"), flag("--sample"), value("--cmd"), value("--save"), flag("--print")])?;
            let mut cmds = Vec::new();
            let mut i = 0;
            while let Some(a) = rest.get(i) {
                if a == "--cmd" {
                    cmds.push(parse_cmd(rest.get(i + 1).ok_or_else(missing)?)?);
                    i += 1;
                }
                i += 1;
            }
            // Every mailbox file it writes, `--save`'s last, is held from before anything is read,
            // as the window holds the file it has open (#2184, #2432). (A run that only reads
            // holds nothing.)
            let mut writes = cmds.clone();
            if let Some(out) = arg_value(&rest, "--save") {
                writes.push(("file.saveAs".to_string(), json!({"path": out})));
            }
            let mut held = Held::default();
            for path in written_by(arg_value(&rest, "--file").as_deref(), &writes) {
                held.take(&path)?;
            }
            let mut s = match (arg_value(&rest, "--file"), rest.iter().any(|a| a == "--sample")) {
                (Some(f), _) => open(&f)?,
                (None, true) => sample(),
                (None, false) => trusting(Session::new(Mailbox::with_local_account("", ""))),
            };
            let print = rest.iter().any(|a| a == "--print");
            // (An import that isn't whole stops nothing that comes after it. A copy does: a permanent
            // delete, or a save, may count on it.)
            let save = arg_value(&rest, "--save");
            let (mut left, mut to_run) = (Vec::new(), cmds.len());
            for (id, params) in cmds {
                let r = s.run(&id, &params).map_err(|e| format!("{id}: {e}"))?;
                to_run = to_run.saturating_sub(1);
                let why = match id.as_str() {
                    "file.import" => left_out(&r),
                    "file.importFolderTree" => tree_left_out(&r),
                    _ => None,
                };
                left.extend(why.map(|why| format!("{id}: {why}")));
                if matches!(id.as_str(), "file.import" | "file.importFolderTree") {
                    say_unchecked(&r);
                }
                say_stays(&r);
                let copy = whole_copy(&id, &r);
                let stop = copy.is_some();
                let not_done = match (to_run > 0, save.is_some()) {
                    (true, true) => "; the commands after it were not run, and the mailbox was not saved",
                    (true, false) => "; the commands after it were not run",
                    (false, true) => "; the mailbox was not saved",
                    (false, false) => "",
                };
                left.extend(copy.map(|why| format!("{why}{not_done}")));
                if print && let Err(e) = print_json(&json!({"command": id, "result": r})) {
                    // (Nobody reading what is printed is no error; what isn't whole still is.)
                    return all_there(left).and(Err(e));
                }
                if stop {
                    return all_there(left);
                }
            }
            if let Some(out) = save {
                let r = s.run("file.saveAs", &json!({"path": out}))?;
                eprintln!("wrote {out}");
                left.extend(whole_copy("file.saveAs", &r));
            }
            all_there(left)
        }
        "sync" => {
            let pos = positionals("sync", &rest, &[value("--account"), flag("--mine")])?;
            let path = pos.first().ok_or_else(missing)?;
            // Held through the whole run, the server's answers included, and the save after it: a
            // window with the file open would send its Outbox again and save over what came (#2432).
            let _held = hold(path)?;
            let (mut s, came) = open_as(path, rest.iter().any(|a| a == "--mine"))?;
            refuse_what_came_with(came)?;
            let account = match arg_value(&rest, "--account") {
                Some(email) => s
                    .mailbox
                    .accounts
                    .iter()
                    .find(|a| a.email.eq_ignore_ascii_case(&email))
                    .map(|a| a.id)
                    .ok_or_else(|| format!("sync: no account {email} in {path}"))?,
                // An account a run is made for before a JMAP account, for which none is made here
                // yet (and the engine says so when it is the only one).
                None => {
                    let accounts = &s.mailbox.accounts;
                    accounts
                        .iter()
                        .find(|a| {
                            a.kind.has_server()
                                && !matches!(
                                    a.kind,
                                    mailcraft_model::AccountKind::Jmap
                                        | mailcraft_model::AccountKind::Exchange
                                        | mailcraft_model::AccountKind::Zimbra
                                )
                        })
                        .or_else(|| accounts.iter().find(|a| a.kind.has_server()))
                        .map(|a| a.id)
                        .ok_or("sync: no account in this mailbox is connected to a mail server")?
                }
            };
            // An account kept in step through Microsoft Graph (R3):
            // its folders, through Graph alone.
            if s.mailbox.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Microsoft) {
                return sync_graph(&mut s, account, path);
            }
            hold_before_sync(&mut s, account);
            let mut request = mailcraft_engine::cmd::account::sync_request(&s, account)?;
            // Secrets come from the environment or a sign-in, never from the command line (which
            // other users can list).
            match request.account.oauth.clone() {
                // An account that signs in on its provider's page: a token that was handed in, or
                // the sign-in itself, with the page's address printed for a browser.
                Some(mut oauth) => {
                    request.access_token = match std::env::var("MAILCRAFT_ACCESS_TOKEN") {
                        Ok(token) => token.into(),
                        Err(_) => {
                            if oauth.client_id.is_empty() {
                                // Never give a Google sign-in the Microsoft app registration.
                                let (variable, built_in) = match oauth.provider {
                                    mailcraft_model::OAuthProvider::Microsoft => {
                                        ("MAILCRAFT_MS_CLIENT_ID", option_env!("MAILCRAFT_MS_CLIENT_ID").unwrap_or_default())
                                    }
                                    mailcraft_model::OAuthProvider::Google => {
                                        ("MAILCRAFT_GOOGLE_CLIENT_ID", option_env!("MAILCRAFT_GOOGLE_CLIENT_ID").unwrap_or_default())
                                    }
                                    // (Its client id is the account's own setting: there is no other.)
                                    mailcraft_model::OAuthProvider::Custom => ("", ""),
                                };
                                if !variable.is_empty() {
                                    oauth.client_id = std::env::var(variable).unwrap_or_else(|_| built_in.to_string());
                                }
                            }
                            let open = |url: &str| {
                                eprintln!(
                                    "sync: open this page in a browser to sign in:
{url}"
                                )
                            };
                            let cancel = std::sync::atomic::AtomicBool::new(false);
                            let signed_in = match oauth.provider {
                                mailcraft_model::OAuthProvider::Microsoft => {
                                    mailcraft_net::oauth::sign_in(&oauth, &request.account.email, &open, &cancel)
                                }
                                // An own provider's client secret, when its client has one, comes
                                // from the environment as the other secrets do (the desktop
                                // program keeps it in the system's credential store).
                                mailcraft_model::OAuthProvider::Custom => {
                                    let secret = client_secret(&oauth, std::env::var("MAILCRAFT_CLIENT_SECRET").ok())?;
                                    mailcraft_net::oauth::sign_in_custom(&oauth, &secret, &request.account.email, &open, &cancel)
                                }
                                mailcraft_model::OAuthProvider::Google => {
                                    let default = option_env!("MAILCRAFT_GOOGLE_CLIENT_SECRET").unwrap_or_default();
                                    let secret = std::env::var("MAILCRAFT_GOOGLE_CLIENT_SECRET").unwrap_or_else(|_| default.to_string());
                                    mailcraft_net::oauth::sign_in_google_at(
                                        &mailcraft_net::oauth::Endpoints::of(&oauth),
                                        &oauth,
                                        &secret,
                                        &request.account.email,
                                        &open,
                                        &cancel,
                                    )
                                }
                            };
                            let tokens = signed_in.map_err(|e| format!("sync: {e}"))?;
                            // (As the window judges it: an own provider's names needn't be the
                            // account's; the mail servers judge its token, #1844 review.)
                            if mailcraft_engine::sync_driver::signed_in_as_other(&request.account, &tokens) {
                                return Err(SOMEONE_ELSE.to_string().into());
                            }
                            tokens.access
                        }
                    };
                }
                None => {
                    request.password =
                        std::env::var("MAILCRAFT_PASSWORD").map_err(|_| "sync: set MAILCRAFT_PASSWORD to the account's password")?.into()
                }
            }
            let result = mailcraft_net::sync(&request);
            let failed = !result.errors.is_empty();
            for e in &result.errors {
                eprintln!("sync: {e}");
            }
            let applied = mailcraft_engine::cmd::account::apply_sync(&mut s, result)?;
            say_stays(&s.run("file.save", &json!({"path": path}))?);
            print_json(&applied)?;
            if failed { Err(Failure::Error("sync: finished with errors".into())) } else { Ok(()) }
        }
        "commands" => {
            positionals("commands", &rest, &[flag("--json")])?;
            let s = Session::empty();
            if rest.iter().any(|a| a == "--json") {
                print_json(&s.registry.describe(s.key_set()))
            } else {
                write_stdout(|o| {
                    for c in s.registry.all() {
                        writeln!(o, "{:<28} {:<30} {:<26} {}", c.id, c.label, c.location, s.key_set().of(c))?;
                    }
                    Ok(())
                })
            }
        }
        "detect" => {
            let pos = positionals("detect", &rest, &[flag("--offline")])?;
            let address = pos.first().ok_or_else(missing)?;
            let mut s = Session::empty();
            // From the address alone first; a domain nobody here knows is asked about (only the
            // domain goes out, never the mailbox name): its mail exchangers, and the servers its
            // own records name (#1063).
            let mut found = s.run("account.preset", &json!({"email": address}))?;
            if found["known"] != true
                && !rest.iter().any(|a| a == "--offline")
                && let Some((_, domain)) = address.rsplit_once('@')
            {
                match mailcraft_net::discover(domain) {
                    Ok(discovered) => {
                        let server = |server: &mailcraft_model::provider::FoundServer| json!({"host": server.server.host, "port": server.server.port, "security": server.server.security.code(), "via": server.via.code()});
                        let mut params = json!({"email": address, "mx": discovered.exchangers});
                        if discovered.incoming.is_some() || discovered.outgoing.is_some() {
                            params["found"] = json!({
                                "incoming": discovered.incoming.as_ref().map(server),
                                "outgoing": discovered.outgoing.as_ref().map(server),
                                "username": discovered.username,
                            });
                        }
                        found = s.run("account.preset", &params)?;
                        found["mx"] = json!(discovered.exchangers);
                    }
                    Err(e) => eprintln!("detect: couldn't look up {domain}: {e}"),
                }
            }
            print_json(&found)
        }
        "parity" => {
            positionals("parity", &rest, &[flag("--markdown")])?;
            let s = Session::empty();
            if rest.iter().any(|a| a == "--markdown") {
                let md = mailcraft_engine::catalog::parity_markdown(&s.registry);
                write_stdout(|o| write!(o, "{md}"))
            } else {
                print_json(&mailcraft_engine::catalog::parity(&s.registry))
            }
        }
        "mcp" => {
            positionals("mcp", &rest, &[value("--connect"), value("--file"), flag("--sample"), value("--files"), value("--allow")])?;
            let allow = allow_classes(&rest)?;
            // Held from before the file is read, until the server ends (a client that hangs up
            // included) or the session opens another mailbox (#2432).
            let held = match (arg_value(&rest, "--connect"), arg_value(&rest, "--file")) {
                (None, Some(f)) => hold(&f)?,
                _ => None,
            };
            let files = match arg_value(&rest, "--files") {
                Some(dir) => Some(mailcraft_mcp::files::FilesDir::new(std::path::Path::new(&dir)).map_err(|e| format!("mcp: {e}"))?),
                None => None,
            };
            let backend: Box<dyn mailcraft_mcp::Backend> = match arg_value(&rest, "--connect") {
                Some(addr) => Box::new(
                    mailcraft_mcp::Remote::connect(&addr)
                        .map_err(|e| format!("mcp: can't reach the MailCraft app at {addr}: {e}"))?
                        .with_allow(allow.clone()),
                ),
                None => {
                    let session = match (arg_value(&rest, "--file"), rest.iter().any(|a| a == "--sample")) {
                        (Some(f), _) => open(&f)?,
                        (None, true) => sample(),
                        (None, false) => trusting(Session::empty()),
                    };
                    Box::new(mailcraft_mcp::Headless::new(session, allow.clone()).holding(held))
                }
            };
            let policy = mailcraft_mcp::tools::Policy { files, allow };
            // A client that hangs up ends the server quietly (`Failure::StdoutClosed`).
            mailcraft_mcp::Server::with_policy(backend, policy).serve(std::io::stdin().lock(), std::io::stdout().lock())?;
            Ok(())
        }
        "--version" | "-V" => write_stdout(|o| writeln!(o, "mailcraft-cli {}", env!("CARGO_PKG_VERSION"))),
        "" | "-h" | "--help" | "help" => write_stdout(|o| write!(o, "{USAGE}")),
        other => Err(Failure::Error(format!("unknown command `{other}`\n\n{USAGE}"))),
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // The window's notes of the mailboxes this installation saved are the command line's too.
    if let Some(settings) = mailcraft_control_key::settings_dir().filter(|_| std::env::var_os("MAILCRAFT_NO_PREFS").is_none()) {
        mailcraft_engine::store::own::note_saves_in(&settings);
    }
    match take_recovery_key(&mut args).map_err(Failure::from).and_then(|()| run(&args)) {
        Ok(()) | Err(Failure::StdoutClosed) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod client_secret_tests;
#[cfg(test)]
mod folder_kinds_tests;
#[cfg(test)]
mod own_provider_hosts_tests;
#[cfg(test)]
mod smtp_sending_tests;
#[cfg(test)]
mod sync_hold_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_string()).collect()
    }

    /// A session of the command line (and of the MCP server it runs) has the system's
    /// authorities for mail handed in, as the window's has (#30): read, whether any were found.
    #[test]
    fn a_session_has_the_systems_authorities_for_mail() {
        assert!(sample().trust_anchors_read().is_some());
        assert!(trusting(Session::empty()).trust_anchors_read().is_some());
        assert!(Session::empty().trust_anchors_read().is_none(), "the engine reads none itself");
    }

    #[test]
    fn options_are_checked_and_positionals_found() {
        let specs = [value("--folder"), flag("--print")];
        assert_eq!(positionals("x", &strings(&["a.mailcraft", "--folder", "Inbox", "b.eml", "--print"]), &specs).unwrap(), ["a.mailcraft", "b.eml"]);
        assert!(positionals("x", &strings(&["--nope"]), &specs).unwrap_err().contains("unknown option --nope"));
        assert!(positionals("x", &strings(&["--folder"]), &specs).unwrap_err().contains("needs a value"));
    }

    #[test]
    fn cmd_values_parse() {
        assert_eq!(parse_cmd("mail.markAllRead").unwrap(), ("mail.markAllRead".to_string(), json!({})));
        assert_eq!(parse_cmd(r#"view.search={"query":"a=b"}"#).unwrap(), ("view.search".to_string(), json!({"query": "a=b"})));
        assert!(parse_cmd("x={nope").is_err());
    }

    #[test]
    fn exports_go_by_extension() {
        assert_eq!(export_command("out.MBOX", None).unwrap().0, "file.exportFolder");
        assert_eq!(export_command("cal.ics", None).unwrap().0, "file.exportCalendar");
        assert_eq!(export_command("m.eml", Some(4)).unwrap().1["id"], 4);
        assert!(export_command("m.eml", None).is_err());
        assert!(export_command("x.docx", None).is_err());
    }

    #[test]
    fn a_scripted_run_changes_the_sample() {
        let dir = std::env::temp_dir().join(format!("mailcraft-cli-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.mailcraft").to_string_lossy().to_string();
        run(&strings(&[
            "run",
            "--sample",
            "--cmd",
            "mail.markAllRead",
            "--cmd",
            r#"folder.new={"name":"From the CLI","parent":null}"#,
            "--save",
            &out,
        ]))
        .unwrap();
        let s = open(&out).unwrap();
        assert!(s.mailbox.folders.iter().any(|f| f.name == "From the CLI"));
        assert_eq!(s.mailbox.unread_count(s.view.folder), 0);
        // Out as .mbox and back in through `convert`.
        let mbox = dir.join("inbox.mbox").to_string_lossy().to_string();
        run(&strings(&["export", &out, &mbox, "--folder", "Inbox"])).unwrap();
        let back = dir.join("back.mailcraft").to_string_lossy().to_string();
        run(&strings(&["convert", &mbox, &back])).unwrap();
        assert_eq!(open(&back).unwrap().mailbox.messages.len(), 13);
        assert!(run(&strings(&["frobnicate"])).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mailbox_kept_with_its_content_folder_opens_exports_and_converts() {
        let dir = std::env::temp_dir().join(format!("mailcraft-cli-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| dir.join(name).to_string_lossy().to_string();
        let long: String = (0..200).map(|i| format!("Line {i} of a long message about the quarter's figures.\r\n")).collect();
        let eml = file("long.eml");
        std::fs::write(&eml, format!("From: Ada <ada@example.org>\r\nTo: avery@example.org\r\nSubject: Figures\r\n\r\n{long}")).unwrap();

        // A mailbox that is worked on (`import` saves it in place) keeps its content beside it.
        let kept = file("kept.mailcraft");
        run(&strings(&["import", &kept, &eml])).unwrap();
        assert!(std::path::Path::new(&format!("{kept}.blobs")).is_dir());
        assert!(!String::from_utf8_lossy(&std::fs::read(&kept).unwrap()).contains("Line 150 of a long message"));
        let s = open(&kept).unwrap();
        let wrote = long.replace("\r\n", "\n");
        let text = |s: &Session| s.mailbox.messages.values().next().unwrap().body.text.replace("\r\n", "\n");
        assert!(text(&s).trim_end() == wrote.trim_end());
        // Again into the same mailbox: the first message's content is found, not written again.
        run(&strings(&["import", &kept, &eml])).unwrap();
        assert_eq!(open(&kept).unwrap().mailbox.messages.len(), 2);
        assert_eq!(std::fs::read_dir(format!("{kept}.blobs")).unwrap().count(), 1);

        // Exported or converted, a mailbox is one file with everything in it.
        let (one, two) = (file("one.mailcraft"), file("two.mailcraft"));
        run(&strings(&["export", &kept, &one])).unwrap();
        run(&strings(&["convert", &kept, &two])).unwrap();
        for single in [&one, &two] {
            assert!(!std::path::Path::new(&format!("{single}.blobs")).exists());
            assert!(std::fs::read_to_string(single).unwrap().contains("Line 150 of a long message"));
            let s = open(single).unwrap();
            assert!(s.mailbox.messages.len() == 2 && text(&s).trim_end() == wrote.trim_end());
        }
        // And it is read wherever a mailbox is.
        run(&strings(&["info", &kept])).unwrap();
        run(&strings(&["list", &one])).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A JMAP account (M6): `sync` makes no run of one yet. As the only account with a server, or
    /// named, it is refused with its reason before anything is asked of a server, and the mailbox
    /// file is left as it was.
    #[test]
    fn sync_makes_no_run_of_a_jmap_account_yet() {
        let dir = std::env::temp_dir().join(format!("mailcraft-cli-jmap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("jmap.mailcraft").to_string_lossy().to_string();
        let mut mb = Mailbox::with_local_account("Ada Lovelace", "ada@example.org");
        let server = mailcraft_model::JmapServer { session: "https://jmap.example/.well-known/jmap".into(), bearer: true };
        let jmap = mailcraft_model::Account {
            email: "ada@jmap.example".into(),
            kind: mailcraft_model::AccountKind::Jmap,
            jmap: Some(server),
            ..Default::default()
        };
        mb.add_account(jmap);
        let bytes = mailcraft_engine::io::write_mailbox(&mb).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let refusal = |args: &[&str]| run(&strings(args)).unwrap_err().to_string();
        let (alone, named) = (refusal(&["sync", &path]), refusal(&["sync", &path, "--account", "ada@jmap.example"]));
        let reason = "ada@jmap.example is a JMAP account, and this version doesn't send and receive with one yet";
        assert!(alone.contains(reason) && named.contains(reason), "{alone} / {named}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

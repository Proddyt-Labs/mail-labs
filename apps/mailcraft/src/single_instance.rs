// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One MailCraft per mailbox.
//!
//! Two windows on one mailbox file would each save over the other's work. So the first to start
//! takes a lock beside the mailbox and listens on a loopback port; one started later (a second
//! click on the shortcut, a `mailto:` link, a file opened from the file manager) finds the lock
//! taken, hands what it was started with to the first, which comes to the front, and exits.
//!
//! Beside the mailbox: `<mailbox>.lock`, held locked for as long as the first one runs (the
//! system lets go of it however the program ends, so a crash leaves nothing to clean up), and
//! `<mailbox>.instance`, the port and a random key (mode 0600 on Unix; elsewhere what the
//! mailbox's folder allows, which is the user's own unless the mailbox was put somewhere shared),
//! removed on exit. A later start tells a window nothing but that it was started, unless nobody else
//! can have written that file ([`open_info`]).
//!
//! The hand-over is a trust boundary (`docs/threat-model.md`) in both directions. The port an
//! `.instance` file names may be another program's by now, another user's even, so a later start
//! first has the listener prove it holds the key on this very connection ([`prove`], as the MCP
//! bridge has the control port do), and sends nothing of the owner's, nor the key, before that.
//! And what comes in is checked: only `127.0.0.1`, one line of JSON of at most [`MAX_LINE`] bytes that must carry the key (compared in constant time), at most
//! [`MAX_ARGS`] things of at most [`MAX_ARG`] bytes each, and each of them checked as anything
//! from outside is ([`checked`]): a `mailto:` link, or a file of a kind MailCraft opens (a
//! message, a calendar or contact file, a folder of mail, a MailCraft mailbox) named by its whole
//! path, that is there, is a file and can be read. Everything else is dropped and counted.
//!
//! Which runs take part: one started on a mailbox file takes part, `--control` or not (a second
//! start on the same file never opens it again, so a run for a test that names the owner's mailbox
//! hands over and exits); one on the sample mailbox, and one without preferences
//! (`MAILCRAFT_NO_PREFS`) that names no `--mailbox`, keep nothing in a file and neither take a
//! lock nor listen at the start, so they never meet the owner's window. A run without preferences
//! that names a mailbox file is guarded for that file.
//!
//! Another mailbox in the same window (#517): a `.mailcraft` file the window opens later (File ›
//! Open, a recent one, a drop, one handed over here) or saves to has its lock taken first
//! ([`Claimer::claim`]); when another MailCraft has it, the window refuses and its own mailbox
//! stays open and locked. Once the window has the other file open ([`Guard::follow`], once a
//! frame), that file is the one later starts are told of (its `.instance`, with the same port and
//! key), and then the lock of the one before is let go of, so a start on that one opens it. After
//! File › New, which keeps nothing in a file, nothing is held. A run that started without a lock
//! (the sample) takes one the same way but doesn't listen: a later start on that file says it is
//! open elsewhere.
//! A lock left by a run that crashed was let go of by the system; its `.instance` file names a
//! port that is no window's any more, and whoever takes the lock next removes it, this program or
//! `mailcraft-cli` (`mailcraft_engine::mailbox_lock`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailcraft_control_key::proof;
use mailcraft_engine::io::{Format, ReadError};
use mailcraft_engine::mailbox_lock::{Lock, Taken, beside, lock, lock_path, resolved};
use serde_json::{Value, json};

use crate::control_server::{keys_match, random_key, write_key_file};
use crate::loopback::{Conn, Opening, listen};

/// Longer lines are refused.
pub(crate) const MAX_LINE: usize = 1 << 20;
/// The most things one start can hand over, and the longest of them.
pub(crate) const MAX_ARGS: usize = 256;
pub(crate) const MAX_ARG: usize = 32 * 1024;
/// The most message files one start can hand over (each is an import and a window).
pub(crate) const MAX_MESSAGES: usize = 32;
/// How long either side gives the other on the connection, for a whole line however slowly it comes.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a later start keeps trying to reach the first (which may itself be starting).
const REACH: Duration = Duration::from_secs(8);

/// How long it keeps trying once it knows that the window can't be handed anything.
const CLOSING: Duration = Duration::from_secs(1);

/// The longest activation token taken.
pub(crate) const MAX_TOKEN: usize = 4096;

/// An activation token (xdg-activation, or a startup-notification id) as it may be passed on:
/// opaque, not empty, at most [`MAX_TOKEN`] bytes, no control character or space. It is never
/// logged: it lets a window raise itself once.
pub(crate) fn token_checked(raw: &str) -> Option<String> {
    let clean = !raw.is_empty() && raw.len() <= MAX_TOKEN && !raw.chars().any(|c| c.is_control() || c.is_whitespace());
    clean.then(|| raw.to_string())
}

/// The token the desktop gave this start (`XDG_ACTIVATION_TOKEN`, else `DESKTOP_STARTUP_ID`), as
/// `get` reads the environment. Only where windows are raised that way.
pub(crate) fn token_from(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].iter().find_map(|name| get(name).as_deref().and_then(token_checked))
}

/// This start's token: none off Linux and the BSDs.
fn own_token() -> Option<String> {
    if cfg!(any(target_os = "linux", target_os = "freebsd")) { token_from(|name| std::env::var(name).ok()) } else { None }
}

/// What starting found.
pub enum Start {
    /// Nobody else has this mailbox open: carry on, and keep the guard for as long as it is open.
    /// The path is the spelling supplied by the owner.
    First(Guard, PathBuf),
    /// Another MailCraft has it open and took what this one was started with: exit.
    Handed,
    /// Another MailCraft has it open and could not be reached: say so and exit.
    Unreachable(Refusal),
}

/// Why nothing was handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Nobody answered, or not as the window that has the mailbox open does.
    Silent,
    /// The window is of a MailCraft that can't prove itself to this one.
    Older,
    /// Others may have written the file that says where the window listens, or it is a link.
    NotOurs,
}

/// Why nothing was handed over, for the owner ([`Why`]) and for the log.
#[derive(Debug)]
pub struct Refusal {
    pub why: Why,
    detail: String,
}

impl<T: Into<String>> From<T> for Refusal {
    fn from(detail: T) -> Self {
        Self { why: Why::Silent, detail: detail.into() }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

/// What later starts handed over: the links and files that passed [`checked`], and how many
/// things didn't.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Handed {
    pub open: Vec<String>,
    pub refused: usize,
    /// The desktop's activation token of the latest start that carried a valid one ([`token_checked`]):
    /// the window comes forward with it where a window may not do so by itself (Wayland, #1059).
    pub token: Option<String>,
}

/// The first instance's hold on a mailbox, and what later starts hand to it.
pub struct Guard {
    held: Arc<Mutex<Held>>,
    rx: Receiver<Handed>,
    wake: Arc<Mutex<Option<egui::Context>>>,
}

/// The locks a window holds: the mailbox it has open, and any it is about to open or save to.
#[derive(Default)]
struct Held {
    /// The path the window reports, as it was given to the session.
    open_path: Option<PathBuf>,
    /// The retiring worker's mailbox path and its lock identity, refreshed only when it changes.
    retiring: Option<(PathBuf, PathBuf)>,
    /// The mailbox the window has open (by its lock file), and its lock: held, not read, the lock
    /// goes when the file is closed. No lock where the file system has none.
    open: Option<(PathBuf, Option<Lock>)>,
    /// Locks taken for mailboxes being opened or saved to, and the lock an old index worker
    /// still needs after its mailbox has closed.
    claimed: Vec<(PathBuf, Option<Lock>)>,
    /// The `.instance` file later starts read, while there is one.
    info: Option<PathBuf>,
    /// What it says (the port and the key), where this window listens.
    told: Option<String>,
}

/// Lets the window take the lock of another mailbox ([`Self::claim`]).
#[derive(Clone)]
pub struct Claimer(Arc<Mutex<Held>>);

impl Claimer {
    /// Take the lock of the mailbox file at `path` as well as what is held: `false` when another
    /// MailCraft has it. A file whose lock can't be had for want of locks is guarded as at the
    /// start: not at all.
    pub fn claim(&self, path: &Path) -> bool {
        let identity = lock_identity(path);
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if held.open.as_ref().is_some_and(|(p, _)| *p == identity) || held.claimed.iter().any(|(p, _)| *p == identity) {
            return true;
        }
        match lock(path) {
            Ok(file) => {
                held.claimed.push((lock_identity(path), file));
                true
            }
            Err(Taken) => false,
        }
    }
}

#[cfg(test)]
thread_local! {
    static LOCK_IDENTITY_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The lock layer puts a linked mailbox's lock beside its target. Compare the lock file
/// as the system spells it, including when the mailbox was opened through a linked folder.
fn lock_identity(mailbox: &Path) -> PathBuf {
    #[cfg(test)]
    LOCK_IDENTITY_LOOKUPS.with(|lookups| lookups.set(lookups.get() + 1));
    let path = lock_path(mailbox);
    std::fs::canonicalize(&path).or_else(|_| std::path::absolute(&path)).unwrap_or(path)
}

/// Take away the file `info` that told later starts of this window, while it says what this one wrote (`told`):
/// another window's, in a folder that has the name of this one's by now, stays.
fn tell_no_more(info: &Path, told: &str) {
    let mut said = String::new();
    let read = mailcraft_engine::store::open_own(info, |o| o.read(true)).and_then(|f| f.take(told.len() as u64 + 1).read_to_string(&mut said));
    if read.is_ok() && said == told {
        let _ = std::fs::remove_file(info);
    }
}

impl Guard {
    /// The window to wake when something is handed over.
    pub fn wake(&self, ctx: &egui::Context) {
        *self.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.clone());
    }

    /// What later starts were started with, since the last look; `Some` (even when empty) says
    /// one of them asked for the window.
    pub fn handed_over(&self) -> Option<Handed> {
        let mut all: Option<Handed> = None;
        while let Ok(handed) = self.rx.try_recv() {
            let all = all.get_or_insert_default();
            all.open.extend(handed.open);
            all.refused = all.refused.saturating_add(handed.refused);
            all.token = handed.token.or(all.token.take());
        }
        all
    }

    /// The window is closing: later starts have nobody to reach from here on.
    pub fn close(&self) {
        let held = self.held();
        if let (Some(info), Some(told)) = (&held.info, &held.told) {
            tell_no_more(info, told);
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// For the window, to take the lock of another mailbox before it opens it or saves to it.
    pub fn claimer(&self) -> Claimer {
        Claimer(self.held.clone())
    }

    pub fn follow_mailbox(&self, session: &mut mailcraft_engine::Session, ctx: &egui::Context) {
        let retiring = session.retiring_word_index_mailbox().map(Path::to_path_buf);
        if retiring.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.follow(session.path.as_deref(), retiring.as_deref());
    }

    /// Once a frame: `now` is the mailbox file the window has open (`None`: one kept in no file).
    /// When it is another than before, its lock (taken by [`Claimer::claim`], or now) becomes the
    /// one held and later starts are told of it, and then the one before is let go of. Locks taken
    /// for a mailbox the window didn't open (it couldn't be read, it was a copy, the owner changed
    /// their mind) are let go of too. Keep the lock named by `retiring` while its worker exits.
    fn follow(&self, now: Option<&Path>, retiring: Option<&Path>) {
        let mut locked = self.held();
        let held = &mut *locked;
        if held.retiring.as_ref().map(|(path, _)| path.as_path()) != retiring {
            held.retiring = retiring.map(|path| (path.to_path_buf(), lock_identity(path)));
        }
        let retiring = held.retiring.as_ref().map(|(_, identity)| identity);
        // Even with unchanged paths, release claims that did not become the open mailbox.
        if held.open_path.as_deref() == now {
            held.claimed.retain(|(path, _)| Some(path) == retiring);
            return;
        }
        held.open_path = now.map(Path::to_path_buf);
        let identity = now.map(lock_identity);
        if held.open.as_ref().map(|(p, _)| p) == identity.as_ref() {
            held.claimed.retain(|(path, _)| Some(path) == retiring);
            return;
        }
        let taken = now.zip(identity).map(|(path, identity)| match held.claimed.iter().position(|(p, _)| *p == identity) {
            Some(i) => held.claimed.swap_remove(i),
            // Not asked for first: taken now if it can be (the window has it open already).
            None => {
                let file = lock(path).unwrap_or_else(|Taken| {
                    log::warn!("another MailCraft holds the lock of the mailbox this window now has open");
                    None
                });
                (lock_identity(path), file)
            }
        });
        held.claimed.retain(|(path, _)| Some(path) == retiring);
        // Later starts on the new one reach this window, and on the old one nobody.
        let info = match (now, &held.told) {
            (Some(path), Some(told)) => {
                let info = beside(&resolved(path), "instance");
                match write_key_file(&info, told) {
                    Ok(()) => Some(info),
                    Err(e) => {
                        log::error!("a second MailCraft won't be able to reach this one: {e}");
                        None
                    }
                }
            }
            _ => None,
        };
        if let (Some(old), Some(told)) = (std::mem::replace(&mut held.info, info), &held.told) {
            tell_no_more(&old, told);
        }
        // Keep the old lock only while the index worker can still write to that mailbox.
        if let Some(old) = std::mem::replace(&mut held.open, taken).filter(|(path, _)| Some(path) == retiring) {
            held.claimed.push(old);
        }
    }
}

/// A window with nothing held yet (the sample, a run without preferences that names no mailbox):
/// it takes the lock of a mailbox file it opens later, and listens for nobody.
pub fn none() -> Guard {
    unguarded(None)
}

/// Take the mailbox, or hand `args` (files, `mailto:` links) to the MailCraft that has it.
pub fn start(mailbox: &Path, args: &[String]) -> Start {
    start_with(mailbox, args, REACH, own_token())
}

struct StartupTarget {
    given: PathBuf,
    mailbox: PathBuf,
    info: PathBuf,
}

impl StartupTarget {
    fn new(mailbox: &Path) -> Self {
        let given = mailbox.to_path_buf();
        let mailbox = resolved(mailbox);
        let mailbox = std::fs::canonicalize(&mailbox).or_else(|_| std::path::absolute(&mailbox)).unwrap_or(mailbox);
        Self { given, info: beside(&mailbox, "instance"), mailbox }
    }

    fn open(self, lock: Option<Lock>) -> Start {
        let guard = match lock {
            Some(lock) => first(&self.mailbox, lock, self.info),
            None => unguarded(Some(&self.mailbox)),
        };
        guard.held().open_path = Some(self.given.clone());
        Start::First(guard, self.given)
    }
}

#[cfg(test)]
pub(crate) fn start_within(mailbox: &Path, args: &[String], reach: Duration) -> Start {
    start_with(mailbox, args, reach, None)
}

pub(crate) fn start_with(mailbox: &Path, args: &[String], reach: Duration, token: Option<String>) -> Start {
    let target = StartupTarget::new(mailbox);
    let lock_path = lock_path(&target.mailbox);
    if let Some(dir) = lock_path.parent() {
        let _ = mailcraft_engine::store::create_private_dir_all(dir);
    }
    match lock(&target.mailbox) {
        Ok(Some(lock)) => target.open(Some(lock)),
        Err(Taken) => hand_over(target, args, reach, token.as_deref()),
        // Nowhere to keep a lock, or a file system without them: start as if alone, as before there
        // was a guard.
        Ok(None) => target.open(None),
    }
}

/// A guard that holds no lock, of `mailbox` (when there is one) all the same, so that a window
/// that moves from it to another file takes that one's lock.
fn unguarded(mailbox: Option<&Path>) -> Guard {
    let held = Held { open: mailbox.map(|m| (lock_identity(m), None)), ..Default::default() };
    Guard { held: Arc::new(Mutex::new(held)), rx: channel().1, wake: Default::default() }
}

/// Listen for later starts. Without a port, a key or the file that tells them, the lock is still
/// held: a later start can't reach this one and says so instead of opening the mailbox twice.
fn first(mailbox: &Path, lock: Lock, info_path: PathBuf) -> Guard {
    let (tx, rx) = channel();
    let wake: Arc<Mutex<Option<egui::Context>>> = Default::default();
    let held = Held { open: Some((lock_identity(mailbox), Some(lock))), ..Default::default() };
    let guard = Guard { held: Arc::new(Mutex::new(held)), rx, wake: wake.clone() };
    let listening = TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr().map(|a| (l, a.port()))).map_err(|e| e.to_string());
    let (listener, port, key) = match listening.and_then(|(l, port)| random_key().map(|key| (l, port, key))) {
        Ok(ready) => ready,
        Err(e) => {
            log::error!("a second MailCraft won't be able to reach this one: {e}");
            return guard;
        }
    };
    let told = json!({"port": port, "key": key}).to_string();
    // (Told again beside another mailbox the window opens later.)
    guard.held().told = Some(told.clone());
    if let Err(e) = write_key_file(&info_path, &told) {
        log::error!("a second MailCraft won't be able to reach this one: {e}");
        return guard;
    }
    guard.held().info = Some(info_path);
    if let Err(e) = listen(listener, ANSWER, move |conn| serve(&conn, &tx, &wake, &key)) {
        log::error!("a second MailCraft won't be able to reach this one: {e}");
    }
    guard
}

/// One line, at most [`MAX_LINE`] long; `None` for anything else.
pub(crate) fn read_line(stream: impl Read) -> Option<String> {
    let mut buf = Vec::new();
    let n = BufReader::new(stream).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf).ok()?;
    if n == 0 || buf.len() > MAX_LINE {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// A later start's challenge, answered, and its one request: its key and what it was started with.
fn serve(conn: &Conn, tx: &Sender<Handed>, wake: &Mutex<Option<egui::Context>>, key: &str) {
    // (The version tells a later start that this is no window of an earlier one, which says `ok`
    // alone.)
    let refuse = || {
        let _ = conn.say(&json!({"ok": false, "version": 2}));
    };
    let Some(mut line) = read_line(conn) else { return };
    // Only what shows the key, until it has been.
    let Some(mut opening) = Opening::read(&line).ok() else { return };
    // Answered once, and only to a start that shows it has the key itself (the ends the other way
    // round: [`prove`]). That one keeps its place from its first line on, however many others come.
    if let Some(nonce) = opening.nonce() {
        let Some((start, window)) = conn.ends() else { return };
        if !proof::proof_ok(key, nonce, window, start, opening.mark().unwrap_or("")) || !conn.keyed() {
            return refuse();
        }
        if conn.say(&json!({"proof": proof::proof(key, nonce, start, window)})).is_err() {
            return;
        }
        let Some(after) = read_line(conn) else { return };
        let Ok(asked) = Opening::read(&after) else { return };
        (line, opening) = (after, asked);
    }
    if !keys_match(opening.key().unwrap_or(""), key) || !conn.keyed() {
        return refuse();
    }
    let Ok(request) = serde_json::from_str::<Value>(&line) else { return };
    // Looking at the files it names takes the time it takes; only the answer is waited for.
    let mut handed = sorted(request.get("open"));
    // A token that isn't one is dropped; the links still open.
    handed.token = request.get("token").and_then(Value::as_str).and_then(token_checked);
    if handed.refused > 0 {
        // (What was refused is not written down: a link can name people.)
        log::warn!("a later start handed over {} things that aren't links or files MailCraft opens", handed.refused);
    }
    conn.set_deadline(Some(ANSWER));
    if tx.send(handed).is_err() {
        return refuse();
    }
    if let Some(ctx) = wake.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        ctx.request_repaint();
    }
    let _ = conn.say(&json!({"ok": true}));
}

/// What a later start sent under `open`: at most [`MAX_ARGS`] things are looked at, and those
/// that pass [`checked`] are kept. Anything that isn't a list is refused whole.
pub(crate) fn sorted(open: Option<&Value>) -> Handed {
    let mut handed = Handed::default();
    let Some(list) = open else { return handed };
    let Some(list) = list.as_array() else {
        handed.refused = 1;
        return handed;
    };
    handed.refused = list.len().saturating_sub(MAX_ARGS);
    let mut messages = 0usize;
    for item in list.iter().take(MAX_ARGS) {
        match item.as_str().and_then(checked) {
            // Each message file is an import and a window: no more than [`MAX_MESSAGES`] at once.
            Some(ok) if is_message_file(&ok) && messages >= MAX_MESSAGES => handed.refused = handed.refused.saturating_add(1),
            Some(ok) => {
                messages = messages.saturating_add(usize::from(is_message_file(&ok)));
                handed.open.push(ok);
            }
            None => handed.refused = handed.refused.saturating_add(1),
        }
    }
    handed
}

/// Whether `what` names a message file (`.eml`), which opens in a window of its own. A link is
/// none, whatever its address ends in.
fn is_message_file(what: &str) -> bool {
    Format::from_extension(what) == Some(Format::Eml)
        && !what.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
        && !mailcraft_ui_egui::files::is_calendar_link(what)
}

/// A link macOS hands the running app in a GetURL Apple event (#514), as the window is to open
/// it: a `mailto:` link alone, the one scheme the bundle declares (`CFBundleURLTypes`), checked
/// as a later start's are ([`checked`]). Anything else is dropped: no other scheme is taken from
/// the system this way, and a `file:` address is never read as a path here.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn link_from_system(url: &str) -> Option<String> {
    if !url.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:")) {
        return None;
    }
    checked(url)
}

/// One thing a later start handed over, as the window is to open it, or `None` when it isn't
/// something MailCraft opens from outside: a `mailto:` link (the compose command reads it as RFC
/// 6068 says, and takes nothing but the recipients, the subject and the body from it), a
/// `webcal://` link whose address Subscribe to Internet Calendar would take, or the
/// whole path of a file of a kind MailCraft opens (`file://` as desktops write one is read as
/// its path), or of one with what another program shared (#3374), that is there, is a file (not a
/// folder, a device or a pipe) and can be read.
/// Nothing with a control character in it passes, nor anything over [`MAX_ARG`] bytes.
pub(crate) fn checked(arg: &str) -> Option<String> {
    if arg.is_empty() || arg.len() > MAX_ARG || arg.chars().any(char::is_control) {
        return None;
    }
    if arg.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:")) {
        return Some(arg.to_string());
    }
    // A calendar link is taken only when its address would be (https in webcal's clothes, no
    // user name, a host): the window asks before it subscribes.
    if mailcraft_ui_egui::files::is_calendar_link(arg) {
        return mailcraft_model::subscription::check_address(arg).is_ok().then(|| arg.to_string());
    }
    let path = mailcraft_ui_egui::files::local_path(arg);
    if path.chars().any(char::is_control) || !Path::new(&path).is_absolute() {
        return None;
    }
    // A mailbox only by its own extension (`.json` is a mailbox to the import, not to a file
    // manager).
    let mailbox = path.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(mailcraft_engine::io::MAILBOX_EXT));
    if !mailcraft_ui_egui::shared_in::is_share(&path) && Format::from_extension(&path)? == Format::Mailbox && !mailbox {
        return None;
    }
    // Opened without waiting and checked through that handle: a pipe or a device where a file was
    // named neither passes nor holds this thread. (The window reads it again the same way, so a
    // file swapped after this check is refused there too.)
    mailcraft_engine::io::regular_file(Path::new(&path)).ok()?;
    Some(path)
}

/// A file named on the command line is named from where this start was run: the first instance
/// runs somewhere else, so it gets the whole path. Links are left as they are.
fn whole(arg: &str) -> String {
    if arg.contains("://") || arg.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:")) {
        return arg.to_string();
    }
    std::path::absolute(arg).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| arg.to_string())
}

/// Give `args` to the instance `target` names, trying for as long as `reach`.
fn hand_over(target: StartupTarget, args: &[String], reach: Duration, token: Option<&str>) -> Start {
    let args: Vec<String> = args.iter().map(|a| whole(a)).collect();
    let mut until = Instant::now() + reach;
    let mut why;
    loop {
        let mut delivery_uncertain = false;
        match try_hand_over(&target.info, &args, token, &mut delivery_uncertain) {
            Ok(()) => return Start::Handed,
            // The first window may already have queued the request. A free lock cannot tell
            // us whether it did, so neither send the request again nor process it here.
            Err(e) if delivery_uncertain => return Start::Unreachable(format!("handover delivery could not be confirmed: {e}").into()),
            // Trying again changes nothing: only for as long as a window that is closing takes.
            Err(e) if e.why != Why::Silent => {
                until = until.min(Instant::now() + CLOSING);
                why = e;
            }
            Err(e) => why = e,
        }
        // The previous window may have released the mailbox while we were trying to reach it.
        if let Ok(Some(acquired)) = lock(&target.mailbox) {
            return target.open(Some(acquired));
        }
        if Instant::now() >= until {
            return Start::Unreachable(why);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The most read of an `.instance` file: a port and a key.
const MAX_INFO: u64 = 4096;

/// Have the program at the other end of `conn` prove that it holds `key`, and so is the window that
/// wrote the `.instance` file: HMAC-SHA256 over a fresh nonce and both ends of this connection
/// (`mailcraft_control_key::proof`; this key is never the control port's). One that only has the
/// port, or passes the challenge on to the window, can't. An older MailCraft can't either: it is
/// handed nothing.
///
/// The challenge carries a mark, the same made with the ends the other way round: it shows the
/// window that this start has the key, without the key, and is no answer to the challenge itself.
fn prove(conn: &Conn, key: &str) -> Result<(), Refusal> {
    let nonce = proof::new_nonce().ok_or("no random bytes for the challenge")?;
    let (window, start) = conn.ends().ok_or("the connection's addresses are unknown")?;
    let mark = proof::proof(key, &nonce, window, start);
    conn.say(&json!({"challenge": nonce, "mark": mark})).map_err(|e| e.to_string())?;
    let answer = read_line(conn).and_then(|line| serde_json::from_str::<Value>(&line).ok()).ok_or("no answer")?;
    let given = answer.get("proof").and_then(Value::as_str).unwrap_or("");
    if !proof::proof_ok(key, &nonce, start, window, given) {
        // (Another program may say so too: then the owner looks for an older window, and nothing was
        // handed to either.)
        if answer.get("ok") == Some(&Value::Bool(false)) && answer.get("version").is_none() {
            let detail = "the MailCraft that has the mailbox open is an older one, which can't prove itself".to_string();
            return Err(Refusal { why: Why::Older, detail });
        }
        return Err("what listens there did not prove it is the MailCraft that has the mailbox open".into());
    }
    Ok(())
}

/// Whether `place` is inside the folder `own`, both the real paths as Windows gives them
/// (`\\?\C:\…`, `\\?\UNC\…`), in which links, short names and case are settled. A whole drive or
/// share is nobody's own.
fn is_inside(place: &str, own: &str) -> bool {
    let Some(rest) = own.strip_prefix(r"\\?\") else { return false };
    let least = if rest.starts_with(r"UNC\") { 4 } else { 2 };
    rest.split('\\').filter(|name| !name.is_empty()).count() >= least
        && place.strip_prefix(own.trim_end_matches('\\')).is_some_and(|inside| inside.starts_with('\\'))
}

/// The `.instance` file, and whether nobody but this user can have written it: by its owner and mode
/// or, on Windows, which says neither without `unsafe`, by its being in the user's profile or the
/// settings folder. A link, which MailCraft never makes there, is refused.
fn open_info(info: &Path) -> Result<(std::fs::File, bool), Refusal> {
    let failed = |e: String| format!("{}: {e}", info.display());
    let (place, own_folder) = if cfg!(windows) {
        // The real folder is judged, and the file opened in that one, whatever a link leads to since.
        let (folder, name) = info.parent().zip(info.file_name()).ok_or("no folder")?;
        let place = std::fs::canonicalize(folder).map_err(|e| failed(e.to_string()))?.join(name);
        let own = [std::env::home_dir(), mailcraft_control_key::settings_dir()];
        let own = own.into_iter().flatten().filter_map(|own| std::fs::canonicalize(own).ok());
        let inside = own.into_iter().any(|own| place.to_str().zip(own.to_str()).is_some_and(|(place, own)| is_inside(place, own)));
        (place, inside)
    } else {
        (info.to_path_buf(), true)
    };
    let file = mailcraft_engine::io::regular_file_itself(&place).map_err(|e| match e {
        ReadError::NotAFile => Refusal { why: Why::NotOurs, detail: failed("a link, or not a file".into()) },
        e => failed(e.to_string()).into(),
    })?;
    let alone = own_folder && mailcraft_engine::io::is_this_users_alone(&file).map_err(|e| failed(e.to_string()))?;
    Ok((file, alone))
}

fn try_hand_over(info_path: &Path, args: &[String], token: Option<&str>, delivery_uncertain: &mut bool) -> Result<(), Refusal> {
    let (file, alone) = open_info(info_path)?;
    // Its key proves only that the listener is who wrote it. One that others may have written is told
    // that MailCraft was started, which brings the window forward if it is the window, and no more.
    if !alone && !args.is_empty() {
        let detail = format!("{}: others than this user may have written it", info_path.display());
        return Err(Refusal { why: Why::NotOurs, detail });
    }
    let token = token.filter(|_| alone);
    let mut info = Vec::new();
    file.take(MAX_INFO).read_to_end(&mut info).map_err(|e| format!("{}: {e}", info_path.display()))?;
    let info: Value = serde_json::from_slice(&info).map_err(|e| format!("{}: {e}", info_path.display()))?;
    let port = info.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0).ok_or("no port")?;
    let key = info.get("key").and_then(Value::as_str).ok_or("no key")?;
    let stream = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), ANSWER).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let conn = Conn::new(stream, ANSWER);
    prove(&conn, key)?;
    conn.set_deadline(Some(ANSWER));
    // An older MailCraft reads only `key` and `open`, so the extra field is ignored there; a start
    // without a token (or an older one) sends none.
    let mut request = json!({"key": key, "open": args});
    if let (Some(token), Some(map)) = (token.and_then(token_checked), request.as_object_mut()) {
        map.insert("token".into(), Value::String(token));
    }
    let mut line = request.to_string();
    if line.len() >= MAX_LINE {
        // (With its newline too long to be read: what to open matters more than the token.)
        line = json!({"key": key, "open": args}).to_string();
    }
    *delivery_uncertain = true;
    (&conn).write_all(format!("{line}\n").as_bytes()).map_err(|e| e.to_string())?;
    conn.set_deadline(Some(ANSWER));
    let answer = read_line(&conn).and_then(|line| serde_json::from_str::<Value>(&line).ok()).ok_or("no answer")?;
    match answer.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(()),
        Some(false) => {
            *delivery_uncertain = false;
            Err("it refused".into())
        }
        None => Err("invalid handover acknowledgement".into()),
    }
}

#[cfg(test)]
#[path = "single_instance_tests.rs"]
mod single_instance_tests;

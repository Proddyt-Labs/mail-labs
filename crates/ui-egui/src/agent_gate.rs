// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent may do through the window (`mailcraft-cli mcp --connect`): the bridge marks
//! every request it sends as an agent's (`ControlRequest::agent`, with what the owner allowed it
//! in advance), and those go through [`mailcraft_engine::agent`]'s gate here. A command that is
//! not for agents, or names a file, is refused; one that needs the owner is asked about in a
//! question over the window ("An agent wants to send …"), whose default answer is no. It runs
//! only on the owner's yes; nobody's answer within [`WAIT_MS`] is a no. While a question is up,
//! no input from the control channel reaches the window, and an agent does nothing but the reads in
//! [`READS`]; so it is while the window has a field for a secret or a question of its own ([`held`]).
//! The owner's own scripts go on, and the yes reaches only what the question showed ([`agent::bind`], kept in the question's own
//! record with the windows as they were): what changed meanwhile makes it do nothing.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::mpsc::Sender;

use egui::vec2;
use mailcraft_engine::agent::{self, Class, Unanswered, Verdict};
use serde_json::{Value, json};

use crate::MailApp;
use crate::control::{ControlRequest, Outcome};
use crate::theme::{Tokens, semibold};
use crate::widgets::primary_button;

/// How long a question waits for the owner (the control channel gives up at 60 s).
pub const WAIT_MS: f64 = 50_000.0;

/// What an agent may still ask for while it is [`held`]: control methods and commands that read, and
/// change nothing of the window, its focus, what is selected, the mailbox or when anything happens.
/// Anything else waits, and so does whatever is added later until somebody lists it here.
pub(crate) const READS: &[&str] = &[
    "app.status",
    "engine.commands",
    "mailbox.inspect",
    "ui.alerts",
    "ui.inspect",
    "ui.parity",
    "account.list",
    "account.senderAddresses",
    "calendar.calendars",
    "calendar.get",
    "calendar.list",
    "category.list",
    "file.encryption",
    "file.info",
    "folder.list",
    "folder.properties",
    "journal.get",
    "journal.list",
    "mail.dueReminders",
    "mail.get",
    "mail.list",
    "notes.get",
    "notes.list",
    "people.get",
    "people.list",
    "sync.progress",
    "tasks.get",
    "tasks.list",
    "todo.list",
    "view.inspect",
];

/// How long an agent is still held once the field for a secret has gone, in milliseconds: what the
/// owner types on meanwhile goes to no field an agent chose.
pub(crate) const AFTER_SECRET_MS: f64 = 3_000.0;

/// How long an agent isn't let ask again about a kind of thing ([`Class`]) the owner said no to: this
/// after the first no, twice as long after each one more, [`MOST_QUIET_MS`] at most. One that comes
/// that long after the last quiet time ended counts as a first one.
pub(crate) const QUIET_MS: f64 = 30_000.0;
pub(crate) const MOST_QUIET_MS: f64 = 3_600_000.0;

/// The noes to a kind of question, and until when it isn't asked again.
pub(crate) type SaidNo = std::collections::HashMap<Class, (u32, f64)>;

/// How long a question is on the screen before a button of it answers, in seconds.
const ENOUGH: f64 = 0.5;

/// The most one frame adds to that: a slow frame, or one that wasn't drawn where the owner looks,
/// isn't time to read in.
const STEP: f64 = 0.1;

/// How often the window is drawn while a question is up, and how long without a frame means that
/// it couldn't be seen, in seconds. (Not every system says so.)
const BEAT: f64 = 0.25;
const LAPSE: f64 = 1.0;

/// How far a button may be from where it stood when the wait began, in points: rounding, not a move.
const STILL: f32 = 0.5;

/// How long a question has been on the screen without a break, over everything in its window and
/// with its buttons in one place: they answer only after [`ENOUGH`] of it, and only a press that
/// began after that.
#[derive(Clone, Default)]
pub(crate) struct OnScreen {
    /// The pass it came on the screen in; none: it isn't.
    since: Option<u64>,
    /// The time of the last frame that showed it, by the toolkit's clock (which nobody sets).
    last: f64,
    shown: f64,
    /// What the window itself took over that frame, in seconds: no time without one.
    work: f64,
    /// Where its buttons stood when the wait began.
    places: Vec<egui::Rect>,
}

impl OnScreen {
    /// It is drawn in this pass, where the owner can see it or not (`seen`): whether its buttons
    /// answer now.
    fn drawn(&mut self, ctx: &egui::Context, seen: bool) -> bool {
        if !seen {
            *self = OnScreen::default();
            return false;
        }
        let now = ctx.input(|i| i.time);
        let since = now - self.last;
        if self.since.is_some() && since >= 0.0 && since - self.work <= LAPSE {
            self.shown += since.min(STEP);
        } else {
            *self = OnScreen { since: Some(ctx.cumulative_pass_nr()), ..OnScreen::default() };
        }
        self.last = now;
        let ready = self.shown >= ENOUGH;
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(if ready { BEAT } else { STEP / 2.0 }));
        ready
    }

    /// Whether its buttons, at `places` in this pass, stand where they stood when the wait began.
    /// The wait starts again when they don't.
    fn stood(&mut self, places: Vec<egui::Rect>) -> bool {
        let near = |a: &egui::Rect, b: &egui::Rect| (a.min - b.min).abs().max_elem() <= STILL && (a.max - b.max).abs().max_elem() <= STILL;
        if self.places.is_empty() {
            self.places = places;
        } else if self.places.len() != places.len() || !self.places.iter().zip(&places).all(|(a, b)| near(a, b)) {
            *self = OnScreen::default();
            return false;
        }
        true
    }
}

/// A question for the owner about what an agent wants.
pub struct Asking {
    pub id: String,
    pub params: Value,
    pub class: Class,
    /// What else it needs, which the question names and a yes covers ([`agent::also`], #473).
    also: Vec<Class>,
    /// The messages an undo or redo would take away, which the question names, and the steps
    /// as they were when it was asked ([`mailcraft_engine::Session::undo_steps_moved`], #473).
    taken: HashSet<u64>,
    steps: u64,
    /// The contacts, events, tasks, calendars and categories it would take away
    /// ([`mailcraft_engine::Session::undo_takes`]): a yes reaches none that came since.
    items: HashSet<String>,
    /// What it would do, after "An agent wants to".
    pub what: String,
    allow: Vec<Class>,
    reply: Sender<Value>,
    deadline: f64,
    /// The mailbox it is about (`Session::openings`): its ids are that mailbox's (#503).
    opening: u64,
    /// The messages a Delete or Move names, with the folder each was in when the owner was asked
    /// (#503).
    counted: Vec<(u64, u64)>,
    /// What the message a `compose.send` would send is warned about (#509): asked about every
    /// time, whatever the agent was allowed, and answered by the owner alone.
    pub warnings: Vec<mailcraft_model::send_warnings::SendWarning>,
    /// The recipient lines of the message a `compose.send` would send, as the owner was asked
    /// about them: a yes doesn't send to others (#509).
    recipients: Value,
    /// What the question showed, kept here and never in the agent's params: the yes reaches that
    /// alone ([`agent::bind`], AU3-24).
    shown: agent::bind::Shown,
    /// And the windows as it saw them (AU3-20).
    windows: crate::windows::Seen,
    on_screen: OnScreen,
    /// The end of it has been on the screen (in a small window it scrolls).
    read: bool,
}

impl Asking {
    /// The agent's answer.
    pub(crate) fn answer(&self, v: Value) {
        let _ = self.reply.send(v);
    }
}

/// The owner's answer to an agent's question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    No,
    Yes,
    /// Yes, with the people outside the organisation moved to Bcc first (a send warned about them).
    MoveToBcc,
}

/// The question on screen: one at a time, as an agent is [`held`] while there is one.
pub type Questions = VecDeque<Asking>;

fn ok(v: Value) -> Outcome {
    Outcome::Done(json!({"ok": true, "result": v}))
}

fn err(e: impl std::fmt::Display) -> Outcome {
    Outcome::Done(json!({"ok": false, "error": e.to_string()}))
}

/// A request from an agent: `Some` when the gate settles it (refused, asked about, or run
/// here), `None` when it goes on as anybody's (looking, a screenshot into the answer).
pub fn screen(app: &mut MailApp, req: &ControlRequest, allow: &[Class]) -> Option<Outcome> {
    // The gate reads the mailbox, and the windows, as the command will find them: requests are
    // handled before the frame follows the zone, and the computer may have been carried to
    // another since the last one (#1674; `Session::run` settles it before anything else).
    app.follow_zone();
    // What an Encrypted message opened to is for the owner's eyes: a picture of the window is not
    // given to an agent while one is on screen (#30 part 6, R23).
    if req.method == "ui.screenshot" && app.decrypted_on_screen() {
        return Some(err(tl!(
            "an Encrypted message is open in the window: its text isn't shown to agents, so there is no screenshot until it is closed"
        )));
    }
    // Nor of a page that shows what an agent is given only on the owner's yes.
    if req.method == "ui.screenshot" && crate::agent_pages::unlisted(app) {
        return Some(err(crate::agent_pages::NO_PICTURE));
    }
    // Whatever an agent does is not the owner's choice of a message (`owner_chose`).
    app.touch_control();
    let id = asked_for(req);
    if held(app) && !READS.contains(&id) {
        return Some(err(held_why(app, id)));
    }
    screen_request(app, req, allow)
}

/// What `req` is for: the command it runs, or its own method.
fn asked_for(req: &ControlRequest) -> &str {
    match req.method.as_str() {
        "engine.execute" | "command" => req.params.get("command").or_else(|| req.params.get("id")).and_then(Value::as_str).unwrap_or(""),
        method => method,
    }
}

/// Whether an agent is kept from everything but [`READS`], whatever it was allowed: while the owner
/// is asked something, by an agent's question or by one of the window's own ([`asks`]), while the
/// window has a field for a secret, and for a moment after ([`AFTER_SECRET_MS`]). So nothing of an
/// agent's moves, covers or rewords the question, takes the keyboard from the field or the field from
/// under the keyboard. (A clock put back doesn't hold it.)
pub(crate) fn held(app: &MailApp) -> bool {
    !app.asking.is_empty() || asks(app) || secret_shown(app) || (0.0..AFTER_SECRET_MS).contains(&(crate::now_ms() - app.secret_at))
}

fn held_why(app: &MailApp, id: &str) -> String {
    let asked = !app.asking.is_empty() || (asks(app) && !secret_shown(app));
    let why = if asked { "the owner is being asked something" } else { "the owner is typing a password or the like" };
    format!("{why}, and until that is over an agent only reads: `{id}` did nothing. Try again later")
}

/// Whether a question of the window's own is up, in any of its windows: whatever it asks about. A
/// dialog that asks ([`crate::dialogs::Dialog::asks`]), the one over a form another dialog waits for,
/// the one of a window that closes, a page of the mailbox's encryption, the first close to the tray.
pub(crate) fn asks(app: &MailApp) -> bool {
    app.dialog.as_ref().is_some_and(crate::dialogs::Dialog::asks)
        || app.dialog_next.is_some()
        || app.windows.asks()
        || app.mailbox_encryption.open()
        || app.tray_asks
}

/// What an agent did in the window last, and the question of the window's own it brought up.
#[derive(Default)]
pub(crate) struct Brought {
    /// Its input, and nothing of the owner's, is played in the frame that begins, and was in the one
    /// before: a question that came up then is its doing.
    plays: bool,
    played: bool,
    /// What can be sent, as it was before that input.
    before: Option<Before>,
    /// What an agent started or changed since the window opened, and how often: the wait of its Send
    /// starts again with each change.
    touched: BTreeMap<Item, u64>,
    /// Why a dialog that the command running now would have brought up didn't come.
    pub(crate) refused: Option<String>,
    /// A question was up in the last run.
    up: bool,
    /// It was an agent's doing: what it was allowed, and until when it waits for the owner.
    until: Option<(Class, f64)>,
}

/// Called in each run of the logic: notes that the window has a field for a secret, and ends the
/// questions nobody answered, an agent's and the window's own that an agent brought up. (The ones the
/// owner brought up, or that came by themselves, wait for as long as it takes.)
pub(crate) fn begin(app: &mut MailApp, now: f64) {
    if secret_shown(app) {
        app.secret_at = now;
    }
    expire(app, now);
    if let Some(before) = app.brought.before.take() {
        mark_changed(app, &before);
    }
    if app.agents_input {
        app.brought.before = Some(Before::now(app));
    }
    mark_windows(app);
    app.send_clicked = false;
    if app.dialog.is_none() {
        app.send_yes = None;
    }
    let played = std::mem::replace(&mut app.brought.played, std::mem::take(&mut app.brought.plays));
    brought_up(app, now, played.then_some(Class::Input));
    if let Some((class, until)) = app.brought.until
        && now >= until
    {
        app.brought.until = None;
        cancel(app);
        keep_answer(app, class, true);
        app.brought.up = asks(app);
    }
}

/// Notes whether a question of the window's own is up and, when it has just come up, that it is an
/// agent's doing, by what it was allowed (`class`; none: it isn't).
fn brought_up(app: &mut MailApp, now: f64, class: Option<Class>) {
    let up = asks(app);
    if !up {
        app.brought.until = None;
    } else if !app.brought.up {
        app.brought.until = class.map(|class| (class, now + WAIT_MS));
    }
    app.brought.up = up;
}

/// Something that goes to other people once its Send is pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Item {
    /// A message being written.
    Compose(u64),
    /// A meeting being filled in, by its window.
    Window(u64),
    /// An item of the calendar.
    Event(u64),
    /// A message of the mailbox (one that waits in the Outbox).
    Message(u64),
}

/// What can be sent, before something an agent does.
pub(crate) struct Before {
    writing: Vec<mailcraft_engine::Compose>,
    events: BTreeMap<u64, std::sync::Arc<mailcraft_model::Event>>,
}

impl Before {
    fn now(app: &MailApp) -> Before {
        Before { writing: app.session.all_composing().cloned().collect(), events: app.session.mailbox.events.clone() }
    }
}

/// Notes what an agent started or changed since `before`. A message is marked so
/// ([`mailcraft_engine::Compose::agent_started`], which Save Draft and Send keep and nothing takes off).
fn mark_changed(app: &mut MailApp, before: &Before) {
    let same = |c: &mailcraft_engine::Compose| before.writing.iter().find(|b| b.id == c.id).is_some_and(|b| crate::dialogs::same_message(b, c));
    let written: Vec<u64> = app.session.all_composing().filter(|c| !same(c)).map(|c| c.id).collect();
    for id in written {
        if let Some(c) = app.session.composing_by_id_mut(id) {
            c.agent_started = true;
        }
        touch(app, Item::Compose(id));
    }
    let was = |id: &u64, e: &std::sync::Arc<mailcraft_model::Event>| before.events.get(id).is_some_and(|b| std::sync::Arc::ptr_eq(b, e));
    let events: Vec<u64> = app.session.mailbox.events.iter().filter(|(id, e)| !was(id, e)).map(|(id, _)| *id).collect();
    for id in events {
        touch(app, Item::Event(id));
    }
}

/// The windows an agent opened are its own from the first frame; and its input may have changed any.
fn mark_windows(app: &mut MailApp) {
    let input = app.agents_input;
    for (id, agents) in app.windows.numbers() {
        if input || agents && !app.brought.touched.contains_key(&Item::Window(id)) {
            touch(app, Item::Window(id));
        }
    }
}

fn touch(app: &mut MailApp, item: Item) {
    let times = app.brought.touched.entry(item).or_default();
    *times = times.saturating_add(1);
}

/// Whether an agent started or changed it.
pub(crate) fn is_agents(app: &MailApp, item: Item) -> bool {
    app.brought.touched.contains_key(&item)
        || match item {
            Item::Compose(id) => app.session.composing_by_id(id).is_some_and(|c| c.agent_started),
            Item::Message(id) => app.session.mailbox.message(id).is_some_and(|m| m.agent_started),
            Item::Window(_) | Item::Event(_) => false,
        }
}

/// An agent's input is played in this frame: what is pressed in it isn't the owner's.
fn injected(app: &MailApp) -> bool {
    app.driven && app.agents_input
}

/// What came of a button that sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    No,
    Sends,
    /// It was pressed, and the owner is asked first.
    Asks,
}

/// The one judge of every button that mails something (`site`: which), drawn now for `item`. The owner's
/// press of one that no agent had a hand in sends. Of one that an agent started or changed, a click of the
/// mouse (or a finger) does, and only once the button has stood in front in one place for as long as a
/// question has to since it came and since the agent's last change; a key asks. An agent's own press asks
/// whatever it is about.
pub(crate) fn send_pressed(app: &mut MailApp, site: &'static str, item: Item, button: &egui::Response) -> Press {
    /// What it was for and the agent's changes by then, how long it has been in front, and whether a press
    /// began since it answers.
    type Seen = (Option<(Item, u64)>, OnScreen, bool);
    let (ctx, layer) = (&button.ctx, button.layer_id);
    let agents = is_agents(app, item);
    let mut answers = true;
    if agents {
        let about = Some((item, app.brought.touched.get(&item).copied().unwrap_or(0)));
        // (Each window of the system has one of its own: they all draw on one layer. Another item in the same
        // place starts the wait again.)
        let key = egui::Id::unique(("agents-send", site, layer, ctx.viewport_id()));
        let (was, mut on, mut pressed) = ctx.data(|d| d.get_temp::<Seen>(key)).unwrap_or_default();
        if was != about {
            (on, pressed) = (OnScreen::default(), false);
        }
        let front = ctx.memory(|m| m.layer_ids().filter(|l| l.order == layer.order && m.areas().is_visible(l)).last().is_none_or(|l| l == layer));
        let seen = !viewport_hidden(ctx) && ctx.input(|i| i.focused) && (layer.order == egui::Order::Background || front);
        let mut ready = on.drawn(ctx, seen);
        on.work = work(app);
        ready &= on.stood(vec![button.rect]);
        if ctx.input(|i| i.pointer.any_pressed()) {
            pressed = ready;
        }
        ctx.data_mut(|d| d.insert_temp(key, (about, on, pressed)));
        answers = ready && pressed;
    }
    if !button.clicked() {
        Press::No
    } else if injected(app) {
        Press::Asks
    } else if !agents {
        Press::Sends
    } else if !ctx.input(|i| i.pointer.any_click()) {
        Press::Asks
    } else if answers {
        Press::Sends
    } else {
        Press::No
    }
}

/// Runs what a button that sends does, as [`send_pressed`] judged it.
pub(crate) fn send(app: &mut MailApp, press: Press, id: &str, params: Value) -> Result<Value, String> {
    match press {
        Press::No => Ok(Value::Null),
        // (A message has more to ask: who it goes to, and whether it can be Encrypted.)
        Press::Sends if id.starts_with("compose.") => {
            app.send_clicked = true;
            app.run(id, params)
        }
        Press::Sends => app.execute(id, params),
        Press::Asks => match send_question(app, id, &params) {
            Some(asked) => asked,
            None => ask(app, id, params),
        },
    }
}

/// Whether the command, as it is given, mails something to somebody (and doesn't only open the dialog
/// that will).
pub(crate) fn mails(app: &MailApp, id: &str, params: &Value) -> bool {
    /// They reach out to the web, and write to nobody.
    const WEB: [&str; 5] = ["ui.downloadPictures", "ui.retryPictures", "ui.joinMeeting", "ui.reportProblem", "category.addToOutlook"];
    !WEB.contains(&id)
        && matches!(agent::classify(&app.session, id, params), agent::Access::Owner(Class::Send) | agent::Access::Asked(Class::Send))
        && crate::dialogs::input_dialog(id, params).is_none()
}

/// What a command that mails something is about.
fn about(params: &Value, id: &str) -> Vec<Item> {
    let of: fn(u64) -> Item = if id.starts_with("calendar.") { Item::Event } else { Item::Message };
    let one = ["id", "event"].into_iter().filter_map(|key| params.get(key).and_then(Value::as_u64));
    let many = params.get("ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64);
    one.chain(many).map(of).collect()
}

/// Before the owner's `id` mails something, by whatever button, key or menu: the question, when an agent
/// started or changed what goes and no click on its Send was let through ([`send_pressed`]), or when it is
/// an agent's input that sends. The yes to a message is for it as it was asked about.
pub(crate) fn send_question(app: &mut MailApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let (clicked, answer) = (std::mem::take(&mut app.send_clicked), std::mem::take(&mut app.send_answer));
    if !mails(app, id, params) {
        return None;
    }
    let injected = injected(app);
    if !matches!(id, "compose.send" | "compose.sendLater") {
        let asks = injected || !answer && about(params, id).into_iter().any(|item| is_agents(app, item));
        return asks.then(|| ask(app, id, params.clone()));
    }
    let written = app.session.compose_named(params).cloned();
    if clicked && !injected {
        // (What it asks besides, and Send Anyway, is for the message as it was clicked on.)
        app.send_yes = written.map(Box::new);
        return None;
    }
    let changed = tl!("Nothing was done: what you were asked about has changed since. Ask again.");
    if let Some(asked) = app.send_yes.as_deref() {
        let same = written.as_ref().is_some_and(|c| crate::dialogs::same_message(asked, c));
        if same && !injected {
            return None;
        }
        if answer {
            let another = written.as_ref().is_none_or(|c| c.id != asked.id);
            app.status(changed);
            // (Another message is in front now, or none: the yes wasn't for it.)
            if another {
                return Some(Err(changed.to_string()));
            }
        }
    }
    (injected || written.is_some_and(|c| c.agent_started)).then(|| ask(app, id, params.clone()))
}

/// Asks the owner before `id` mails something: whom a message goes to and its subject, or what the command
/// does as an agent's question says it.
fn ask(app: &mut MailApp, id: &str, params: Value) -> Result<Value, String> {
    let shown = |text: &str| text.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect::<String>();
    let mut params = if params.is_object() { params } else { json!({}) };
    let message = app.session.compose_named(&params).filter(|_| matches!(id, "compose.send" | "compose.sendLater")).cloned();
    let mut text = if message.as_ref().is_some_and(|c| c.agent_started) {
        tl!("An agent or a script wrote or changed this message. Send it?").to_string()
    } else {
        let what = match agent::check(&app.session, id, &params, &[]) {
            Verdict::Ask(_, what) => what,
            _ => id.to_string(),
        };
        crate::i18n::fmt(tl!("An agent wants to {what}."), &[("what", shown(&what).chars().take(agent::MAX_QUESTION).collect::<String>().trim())])
    };
    if let Some(c) = &message {
        for (label, line) in [(tl!("To"), &c.to), (tl!("Cc"), &c.cc), (tl!("Bcc"), &c.bcc), (tl!("Subject"), &c.subject)] {
            if !line.trim().is_empty() {
                text.push_str(&format!("\n\n{}", crate::i18n::with_reason(label, &shown(line))));
            }
        }
    }
    // (Send Later takes the message in front only, which is held to the yes by its id.)
    if let Some(c) = message.as_ref().filter(|_| id == "compose.send") {
        params["compose"] = json!(c.id);
    }
    let with = message.as_ref().map_or(json!({}), |c| json!({"compose": c.id}));
    let mut ask = crate::dialogs::Question::new(tl!("Send This Message?"), text, tl!("Send"), with);
    if message.is_none() {
        ask.title = tl!("An Agent Is Asking").to_string();
        ask.action = tl!("Yes").to_string();
    }
    ask.message = message.map(Box::new);
    let dialog = crate::dialogs::Dialog::Confirm { command: id.to_string(), params, ask: Box::new(ask) };
    let asked = app.ask_in(Some(dialog), "confirm");
    app.question_by_hand = None;
    asked
}

/// Why an agent's command doesn't bring up `dialog`. It brings up those that change nothing whatever is
/// pressed in them. Any other only when it was allowed all that the dialog's buttons and keys run, something
/// that needs the owner among it; and none that works on a message the owner has written in. `None` outside
/// an agent's command, too.
pub(crate) fn dialog_refused(app: &MailApp, dialog: &crate::dialogs::Dialog) -> Option<String> {
    let allow = app.session.agent.as_deref()?;
    let runs = dialog.runs(app);
    let (first, _) = runs.first()?;
    let may = |allow: &[Class], (id, params): &(&str, Value)| matches!(agent::check(&app.session, id, params, allow), Verdict::Run);
    if let Some((id, _)) = runs.iter().find(|run| !may(allow, run)) {
        return Some(refused_for(id));
    }
    let writes = |id: &str| ["compose.", "insert.", "edit."].iter().any(|group| id.starts_with(group));
    let owners = app.session.all_composing().any(|c| c.owner_changed);
    (runs.iter().all(|run| may(&[], run)) || owners && runs.iter().any(|(id, _)| writes(id))).then(|| refused_for(first))
}

fn refused_for(id: &str) -> String {
    let what = if agent::access(id).is_some_and(|access| access != agent::Access::Never) {
        format!("which changes something: call `{id}` itself (the owner is asked where that needs them)")
    } else {
        "which is the owner's alone".to_string()
    };
    format!("that dialog has a button or a key that runs `{id}`, {what}. Nothing was opened")
}

/// The window's own question goes as its Cancel makes it go.
fn cancel(app: &mut MailApp) {
    use crate::dialogs::Dialog;
    app.windows.stay();
    if app.dialog_next.take().is_some() {
        return;
    }
    match &mut app.dialog {
        Some(Dialog::Form(form)) => form.stop_asking(),
        Some(dialog) if dialog.asks() => {
            let left = match dialog {
                Dialog::DiscardDraft { then, params, .. } => Some((then.clone(), params.clone())),
                _ => None,
            };
            app.stored_copy = None;
            app.set_dialog(None);
            if let Some((then, params)) = left {
                crate::dialogs::leave_message(app, "cancel", &then, params);
            }
        }
        _ => {}
    }
}

/// Called before a frame's input is taken: what an agent sent before it was [`held`] isn't played.
/// `owners`: the owner presses something in it too, and a question it brings up is theirs.
pub(crate) fn drop_input(app: &mut MailApp, owners: bool) {
    if app.agents_input && held(app) {
        app.synthetic.clear();
    }
    app.agents_input &= !app.synthetic.is_empty();
    app.brought.plays = app.agents_input && !owners;
}

fn screen_request(app: &mut MailApp, req: &ControlRequest, allow: &[Class]) -> Option<Outcome> {
    let p = &req.params;
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    match req.method.as_str() {
        "engine.commands" | "mailbox.inspect" | "ui.inspect" | "ui.alerts" | "ui.parity" | "app.status" => None,
        "ui.screenshot" if given("path") => Some(err("agents don't name files: the screenshot comes back in the answer (leave out `path`)")),
        "ui.screenshot" | "ui.resize" | "ui.focus" => None,
        "ui.click" | "ui.move" | "ui.drag" | "ui.key" | "ui.text" => {
            if !allow.contains(&Class::Input) {
                Some(err(format!(
                    "clicking and typing in the window needs the owner: {}. Only the owner can let an agent do this, by starting the bridge with `mailcraft-cli mcp --allow input`",
                    Class::Input.what()
                )))
            } else if let Some(why) = not_again(app, Class::Input) {
                Some(err(why))
            } else {
                app.agents_input = true;
                None
            }
        }
        "engine.execute" | "command" => {
            let id = p.get("command").or_else(|| p.get("id")).and_then(Value::as_str).unwrap_or("").to_string();
            let params = p.get("params").cloned().filter(|v| !v.is_null()).unwrap_or(json!({}));
            Some(gate(app, req, &id, params, allow))
        }
        "app.quit" | "auth" | "ui.minimize" => Some(err(format!("`{}` isn't available to agents", req.method))),
        other => Some(gate(app, req, other, p.clone(), allow)),
    }
}

/// Whether the window shows a field for a password, a passphrase, a PIN, a recovery key or a private
/// address: in a dialog, on the pages of the mailbox's encryption, or in File.
fn secret_shown(app: &MailApp) -> bool {
    app.dialog.as_ref().is_some_and(crate::dialogs::Dialog::asks_for_a_secret)
        || app.mailbox_encryption.asks_for_a_secret()
        || (app.ui.backstage && app.subscribed.again.as_ref().is_some_and(|(id, ..)| app.subscription_needs_address(*id)))
}

/// The dialogs an agent opens by name (`ui.dialog`): those that show something, or collect what a
/// command then does. Never a question of the window's own, which is the window's to ask; nor one that
/// is new, until somebody lists it here.
pub(crate) const OPENS: &[&str] = &[
    "about",
    "account",
    "accountSettings",
    "addReminder",
    "attachItem",
    "automaticReplies",
    "businessCard",
    "categories",
    "commands",
    "contact",
    "contributors",
    "copyItems",
    "dateTime",
    "davPassword",
    "davSettings",
    "delay",
    "digitalSignatures",
    "editContact",
    "editEvent",
    "editTask",
    "emailCalendar",
    "event",
    "find",
    "folder",
    "folderProperties",
    "followUpDate",
    "forwardMeeting",
    "gnomeAccounts",
    "goToDate",
    "insertCalendar",
    "junkOptions",
    "link",
    "meeting",
    "mergeContacts",
    "moveContacts",
    "moveItems",
    "openCalendar",
    "password",
    "print",
    "proposals",
    "proposeTime",
    "replace",
    "replyTo",
    "reportProblem",
    "rules",
    "searchCalendar",
    "searchFavorite",
    "sendLater",
    "sendTime",
    "senders",
    "sharedMailbox",
    "snooze",
    "spelling",
    "subscribe",
    "symbol",
    "syncProblems",
    "syncProgress",
    "task",
    "taskRecurrence",
    "testers",
    "tracking",
    "viewSource",
    "wordCount",
];

/// Why an agent's command doesn't bring up a question of the window's own: only the window asks in
/// its own name.
fn asks_as_the_window(app: &MailApp, id: &str, params: &Value) -> Option<String> {
    let text = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or("");
    let asks = match id {
        // (They read a file by its path as they open.)
        "ui.dialog" if text("name") == "importPst" => return Some(refused_for("file.importPst")),
        "ui.dialog" if text("name") == "importTree" => return Some(refused_for("file.importFolderTree")),
        "ui.dialog" => !OPENS.contains(&text("name")) || (text("name") == "editEvent" && crate::dialogs::opening_question(app, params).is_some()),
        // (A page the owner let an agent bring up, and that nobody answered.)
        "ui.graphSwitch" => return not_again(app, Class::Accounts),
        _ => false,
    };
    asks.then(|| format!("`{id}` would bring up a question of the window's own, or a dialog agents don't open: nothing was done"))
}

fn gate(app: &mut MailApp, req: &ControlRequest, id: &str, params: Value, allow: &[Class]) -> Outcome {
    // Numbers are read as the commands read them (`12.0` is `12`), once: what is judged, asked about, held
    // to the yes and run is this one value.
    let mut params = mailcraft_engine::p::plain_numbers(params);
    if let Some(why) = asks_as_the_window(app, id, &params) {
        return err(why);
    }
    // What the owner is writing is saved first when that is due: not while a question is up, whose
    // yes is for the messages as they are now.
    if !held(app) {
        app.save_due_drafts();
    }
    // The question names the people the window would write to, as the form has them now.
    if id == "ui.eventWindow" && params.is_object() {
        let people = crate::windows::event_window_people(app, &params);
        params["attendees"] = json!(people);
    }
    let params = crate::agent_takes::named(app, id, as_the_window_has_it(app, id, params));
    if let Some(why) = overwrites(app, id, &params) {
        return err(why);
    }
    // A send warning is the owner's to answer, every time (#509).
    let (params, warnings) = crate::send_warnings::for_agent(app, id, params);
    match agent::check(&app.session, id, &params, allow) {
        // A read of a message of which only the server's preview is here waits for it to be
        // downloaded, and is answered then (`graph_fetch::agents`).
        Verdict::Run if warnings.is_empty() => match crate::graph_fetch::agents::wait(app, &req.reply, id, &params, allow) {
            Some(waits) => waits,
            None => run(app, id, params, allow, None, false),
        },
        Verdict::Run => {
            let what = agent::describe(&app.session, id, &params);
            if what.chars().count() > agent::MAX_QUESTION {
                return err(format!(
                    "`{id}` is too large to show the owner in a question, and the owner is never asked about what they can't read in full: do it in smaller steps"
                ));
            }
            queue(app, req, id, params, (Class::Send, what), allow, warnings)
        }
        Verdict::Refuse(why) => err(why),
        Verdict::Ask(class, what) => match crate::agent_takes::no_side(app, id, &params) {
            Some(why) => err(why),
            None => queue(app, req, id, params, (class, what), allow, warnings),
        },
    }
}

/// Why the owner isn't asked about a `class` of thing: they said no to one not long ago.
fn not_again(app: &MailApp, class: Class) -> Option<String> {
    let left = app.said_no.get(&class)?.1 - crate::now_ms();
    // (More than that is a clock that was put back.)
    (left > 0.0 && left <= MOST_QUIET_MS).then(|| {
        format!(
            "the owner said no to this kind of thing (`{}`: {}), or didn't answer, and isn't asked about it again for {} seconds: nothing was done",
            class.as_str(),
            class.what(),
            (left / 1000.0).ceil()
        )
    })
}

/// Keep the owner's answer to a question about a `class` of thing.
fn keep_answer(app: &mut MailApp, class: Class, no: bool) {
    if !no {
        app.said_no.remove(&class);
        return;
    }
    let now = crate::now_ms();
    let noes = app.said_no.get(&class).filter(|(_, until)| now - until < MOST_QUIET_MS).map_or(1, |(noes, _)| noes.saturating_add(1));
    let quiet = (QUIET_MS * 2f64.powi(noes.min(20) as i32 - 1)).min(MOST_QUIET_MS);
    app.said_no.insert(class, (noes, now + quiet));
}

/// Put the question about what an agent wants to the owner.
fn queue(
    app: &mut MailApp,
    req: &ControlRequest,
    id: &str,
    mut params: Value,
    (class, what): (Class, String),
    allow: &[Class],
    warnings: Vec<mailcraft_model::send_warnings::SendWarning>,
) -> Outcome {
    if let Some(why) = not_again(app, class) {
        return err(why);
    }
    // The message asked about is the one that goes, whichever is current when the owner answers.
    if id == "compose.send" && params.is_null() {
        params = json!({});
    }
    if id == "compose.send"
        && params.get("compose").is_none()
        && let (Some(compose), Some(map)) = (app.session.compose_id(), params.as_object_mut())
    {
        map.insert("compose".into(), json!(compose));
    }
    let Some(shown) = agent::bind::Shown::new(&app.session, id, &params, &what) else {
        return err(format!("`{id}` isn't available to agents: what it acts on can't be shown to the owner"));
    };
    let counted = match counted(app, id, &params) {
        Ok(counted) => counted,
        Err(why) => return err(why),
    };
    let also = agent::also(&app.session, id, &params, class);
    let (taken, items) = undo_takes(app, id);
    let steps = app.session.undo_steps_moved();
    let recipients = if id == "compose.send" { crate::send_warnings::snapshot(app, &params) } else { Value::Null };
    app.asking.push_back(Asking {
        id: id.to_string(),
        recipients,
        counted,
        params,
        class,
        also,
        taken,
        steps,
        items,
        what,
        allow: allow.to_vec(),
        reply: req.reply.clone(),
        deadline: crate::now_ms() + WAIT_MS,
        opening: app.session.openings(),
        warnings,
        shown,
        windows: crate::windows::seen(app),
        on_screen: OnScreen::default(),
        read: false,
    });
    attention(app);
    Outcome::Pending
}

/// A question came while the window is minimized or another program is in front: the taskbar
/// says so until the owner comes to it, for the question is drawn only in the window.
fn attention(app: &MailApp) {
    let Some(ctx) = &app.ctx else { return };
    let away = ctx.input(|i| {
        let v = i.viewport();
        v.minimized == Some(true) || v.focused == Some(false)
    });
    if away {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
    }
}

/// Each frame, minimized too (`MailApp::logic`; the question is drawn only in `ui`, which doesn't
/// run then): a question nobody answered in time is a no, and the agent is told so before the
/// control channel gives up on its own (else it hears only "timeout", while the question stays
/// in the window unanswered). A frame comes when the first one waiting runs out.
pub fn tick(app: &mut MailApp, ctx: &egui::Context) {
    let now = crate::now_ms();
    expire(app, now);
    if let Some(a) = app.asking.front() {
        ctx.request_repaint_after(std::time::Duration::from_millis((a.deadline - now).max(1.0) as u64));
    }
}

/// `params` with what the window would lose (`unsaved`), as it has it now and never as the agent
/// says (#494): an appointment, a contact or a task with changes that aren't saved, in the dialog
/// that `ui.closeDialog` closes or `ui.dialog` puts another in place of, or in a window of its
/// own that `ui.closeWindow` closes, or that closes with its appointment when that is taken away.
/// (Another mailbox in view waits for them: [`overwrites`].)
fn as_the_window_has_it(app: &MailApp, id: &str, mut params: Value) -> Value {
    let removes = matches!(id, "calendar.delete" | "calendar.removeCalendar" | "edit.undo" | "edit.redo")
        || (id == "calendar.paste" && params.get("cut").and_then(Value::as_bool) == Some(true));
    if !removes && !matches!(id, "ui.closeDialog" | "ui.dialog" | "ui.closeWindow") {
        if let Some(fields) = params.as_object_mut() {
            fields.remove("unsaved");
        }
        return params;
    }
    if !params.is_object() {
        params = json!({});
    }
    let closes = id == "ui.closeDialog" || params.get("name").and_then(Value::as_str).is_some_and(|n| crate::sync_panel::Panel::named(n).is_none());
    let unsaved = match &app.dialog {
        _ if id == "ui.closeWindow" => crate::windows::closing_unsaved(app, &params),
        _ if removes => crate::windows::removing_unsaved(app, id, &params),
        Some(crate::dialogs::Dialog::Form(form)) if closes => form.unsaved(),
        _ => None,
    };
    if let Some(fields) = params.as_object_mut() {
        fields.remove("unsaved");
        if let Some(unsaved) = unsaved {
            fields.insert("unsaved".into(), unsaved);
        }
    }
    params
}

/// Why an agent's command can't run at all while the owner is changing what it would overwrite
/// or take away (#494): what the owner typed in an appointment's window (`ui.openWindow` of
/// another time proposed, `ui.eventWindow` closing the recurrence they are filling in), or the
/// appointment, contact or task they are changing in the dialog, which another mailbox in view
/// takes away too; or the draft of the message the owner is writing, as an undo or a redo would
/// put it back. Nothing in the window can be asked about it: the form stays whatever the answer. (What takes away a mailbox or the steps to undo is refused here, before it runs:
/// `Session::run` puts back the mailbox of a command it refuses, not the rest.) A New or Open
/// that would wait for the mailbox to be saved first is refused too: it would run later, when
/// the owner may be writing.
fn overwrites(app: &MailApp, id: &str, params: &Value) -> Option<String> {
    if crate::windows::overwrites_unsaved(app, id, params) {
        return Some(format!(
            "`{id}` would overwrite what the owner typed in an appointment's window and hasn't saved; nothing was done. Try again once the owner has saved or closed it"
        ));
    }
    // The draft of the message the owner is writing, put back as it was before a later save or
    // taken away: the message would then be "in Drafts" without what was written since.
    let redo = id == "edit.redo";
    if matches!(id, "edit.undo" | "edit.redo")
        && app.session.all_composing().filter(|c| c.owner_changed).any(|c| c.draft.is_some_and(|d| app.session.undo_changes_message(redo, d)))
    {
        return Some(format!(
            "`{id}` would put back an earlier draft of the message the owner is writing, or take it away; nothing was done. Try again once the owner has closed the message"
        ));
    }
    if matches!(id, "file.new" | "file.open") && app.waits_for_save() {
        return Some(format!("`{id}` would wait for the mailbox to be saved first; nothing was done. Try again in a moment"));
    }
    if crate::windows::replaces_unsaved(app, id).is_some() {
        return Some(format!(
            "`{id}` would take away what the owner typed in an appointment's window and hasn't saved; nothing was done. Try again once the owner has saved or closed it"
        ));
    }
    // (A form is set aside while the command runs, so that the command itself wouldn't see it.)
    if let Some(item) = changing_in_the_dialog(app)
        && (matches!(id, "file.new" | "file.open") || crate::windows::takes_away(app, id, params, item))
    {
        return Some(format!(
            "`{id}` would take away what the owner is changing in the dialog and hasn't saved; nothing was done. Try again once the owner has saved or closed it"
        ));
    }
    crate::windows::takes_the_dialog(app, id)
        .then(|| format!("`{id}` would close a dialog that the owner has open; nothing was done. Try again once the owner has closed it"))
}

/// The appointment, contact or task the owner is changing in the dialog, with changes that
/// aren't saved.
fn changing_in_the_dialog(app: &MailApp) -> Option<mailcraft_model::Id> {
    match &app.dialog {
        Some(crate::dialogs::Dialog::Form(form)) if form.changed() => form.editing(),
        _ => None,
    }
}

/// Run for an agent: what the command does is held to `allow` (`Session::agent`). A form in the
/// dialog with changes the owner hasn't saved stays where it is (#494): set aside while the
/// command runs, it comes back after it, and a dialog the command opened in its place isn't
/// shown. (Closing it, or another dialog in its place, was asked about: `unsaved`.) Nor does the
/// command take away an appointment the owner is changing: in that form, or in a window unless
/// the owner said yes to what the window would lose (`unsaved`).
/// `only`: of a folder's messages and folders, the command takes none but these (the owner's yes, AU3-24).
/// `yes`: the owner was asked about this very command, and said yes.
pub(crate) fn run(app: &mut MailApp, id: &str, params: Value, allow: &[Class], only: Option<agent::bind::Only>, yes: bool) -> Outcome {
    // Encrypt is turned off for a message only by the owner's own hand (#30 part 7): an agent's
    // command is refused here too, on whatever path it reached here (CodeRabbit on #1116).
    if let Some(e) = crate::encryption::refused_from_outside(app, id, &params) {
        return err(e);
    }
    let said_yes = params.get("unsaved").is_some_and(|v| !v.is_null());
    let asked = said_yes && (matches!(id, "ui.closeDialog" | "ui.dialog") || id == "ui.closeWindow" && crate::windows::closes_dialog(app, &params));
    let owners = match &app.dialog {
        Some(crate::dialogs::Dialog::Form(form)) if form.changed() && !asked => app.dialog.take(),
        _ => None,
    };
    let mut changing = if said_yes { Vec::new() } else { crate::windows::changing_events(app) };
    // (A question names windows only, never the form set aside.)
    if let Some(crate::dialogs::Dialog::Form(form)) = &owners
        && let Some(item) = form.editing()
    {
        changing.push(item);
    }
    app.session.agent = Some(allow.to_vec());
    app.session.by_owner = Some(yes);
    app.session.owner_changing = changing;
    app.session.only_shown = only;
    let class = match agent::access(id) {
        Some(agent::Access::Owner(class) | agent::Access::Asked(class)) => class,
        _ => Class::Input,
    };
    let owner = app.windows.dialog_for;
    let before = (!READS.contains(&id)).then(|| Before::now(app));
    let asked_before = asks(app);
    // (Mail it brings in from a file is its own, whatever the file says of it, and may become a draft.)
    let newest = id.starts_with("file.import").then(|| app.session.mailbox.messages.keys().next_back().copied().unwrap_or(0));
    app.brought.refused = None;
    let r = app.execute(id, params);
    // (Not every command looks whether its dialog came up.)
    let r = match app.brought.refused.take() {
        Some(why) if r.is_ok() => Err(why),
        _ => r,
    };
    if let Some(before) = before {
        mark_changed(app, &before);
    }
    if id == "ui.eventWindow" {
        let windows: Vec<u64> = app.windows.numbers().into_iter().map(|(id, _)| id).collect();
        windows.into_iter().for_each(|id| touch(app, Item::Window(id)));
    }
    mark_windows(app);
    if let Some(newest) = newest {
        let brought: Vec<u64> = app.session.mailbox.messages.keys().copied().filter(|id| *id > newest).collect();
        for id in brought {
            if let Ok(m) = app.session.mailbox.message_mut(id) {
                m.agent_started = true;
            }
        }
    }
    if !asked_before {
        brought_up(app, crate::now_ms(), Some(class));
    }
    // (The owner said yes to this one already.)
    if asked && id == "ui.dialog" && r.is_ok() {
        app.show_next_dialog();
    }
    (app.session.agent, app.session.by_owner) = (None, None);
    app.session.owner_changing = Vec::new();
    app.session.only_shown = None;
    if let Some(form) = owners {
        // The form was only set aside. A dialog the command opened is not shown, and the form
        // is still the one its window had open.
        let opened = app.dialog.replace(form);
        if let Some(owner) = owner {
            app.windows.claim_dialog(owner);
        }
        if let Some(opened) = opened {
            return err(format!(
                "`{id}` ran, but the dialog \"{}\" it opened would have taken the place of a form the owner is filling in and hasn't saved: the form stays, and that dialog wasn't shown. Try again once the owner has closed the form",
                opened.name()
            ));
        }
    }
    match r {
        Ok(v) => ok(v),
        Err(e) => err(e),
    }
}

/// The messages an agent's Delete or Move names (`ids` or `id`, which it must: [`agent::NEEDS_IDS`])
/// and the folder each is in, as the owner is asked about them (#503). One that isn't in the
/// mailbox is refused, never asked about: a message that comes in meanwhile, or one an undo puts
/// back, could take its id, and the yes would reach a message the owner wasn't shown.
fn counted(app: &MailApp, id: &str, params: &Value) -> Result<Vec<(u64, u64)>, String> {
    if !matches!(id, "mail.delete" | "mail.deletePermanently" | "mail.move") {
        return Ok(Vec::new());
    }
    let mb = &app.session.mailbox;
    let named = mailcraft_engine::p::ids_strict(params).ok().flatten().unwrap_or_default();
    named
        .into_iter()
        .map(|m| {
            mb.message(m).map(|x| (m, x.folder)).ok_or_else(|| format!("`{id}` names message {m}, which isn't in the mailbox: nothing was done"))
        })
        .collect()
}

/// `params` with only those of the `counted` messages that are still in the folder they were
/// counted in: one moved meanwhile (on another device, which a Send/Receive brings while the
/// question is open) or gone is left out, as the window's own question does (#503). None when none
/// is left.
fn still_where_counted(app: &MailApp, counted: &[(u64, u64)], mut params: Value) -> Option<Value> {
    if counted.is_empty() {
        return Some(params);
    }
    let mb = &app.session.mailbox;
    let kept: Vec<u64> = counted.iter().filter(|(m, f)| mb.message(*m).is_some_and(|x| x.folder == *f)).map(|(m, _)| *m).collect();
    if kept.is_empty() {
        return None;
    }
    if kept.len() < counted.len() {
        let map = params.as_object_mut()?;
        map.remove("id");
        map.insert("ids".into(), json!(kept));
    }
    Some(params)
}

/// The messages, and the contacts and the like, an agent's undo or redo would take away (none
/// for any other command), as sets: an undo of a large import is looked up in, not walked.
fn undo_takes(app: &MailApp, id: &str) -> (HashSet<u64>, HashSet<String>) {
    match id {
        "edit.undo" | "edit.redo" => {
            let (taken, items) = app.session.undo_takes(id == "edit.redo");
            (taken.into_iter().collect(), items.into_iter().collect())
        }
        _ => (HashSet::new(), HashSet::new()),
    }
}

/// The owner's yes or no to the question on screen.
pub fn answer(app: &mut MailApp, yes: bool) {
    answer_with(app, if yes { Answer::Yes } else { Answer::No });
}

/// The owner's answer to the question on screen.
pub fn answer_with(app: &mut MailApp, said: Answer) {
    let Some(a) = app.asking.pop_front() else { return };
    keep_answer(app, a.class, said == Answer::No);
    // (Asked again of the mailbox the command will run on, as `screen` asks.)
    app.follow_zone();
    // (What an agent asked for, run on the owner's yes, is still the agent's doing.)
    app.touch_control();
    let clock = app.session.clock.zone;
    let out = if a.opening != app.session.openings() {
        err(format!("another mailbox was opened before the owner answered about `{}`: nothing was done", a.id))
    } else if said != Answer::No {
        // Asked again: what it would do may have changed while the question was up. So may what
        // the window would lose: another form than the one named isn't lost on this yes.
        let params = as_the_window_has_it(app, &a.id, a.params.clone());
        let Some(params) = still_where_counted(app, &a.counted, params) else {
            let out = err(format!("what `{}` was asked about has gone or moved since the owner was asked: nothing was done", a.id));
            if let Outcome::Done(v) = out {
                let _ = a.reply.send(v);
            }
            return;
        };
        // The yes is checked and run by one zone: the system is asked for this computer's again
        // every few seconds, and a time in the question is by it.
        app.session.clock.zone = Some(app.session.system_zone());
        let lost = params.get("unsaved").filter(|u| !u.is_null());
        let other = lost.is_some() && lost != a.params.get("unsaved");
        let verdict = agent::answered(&app.session, &a.id, &params, &a.allow, a.class);
        // What else it needs now, which the yes covers only when the question named it (#473).
        let also = agent::also(&app.session, &a.id, &params, a.class);
        // Nor does it cover another step than the one asked about, or other messages, drafts,
        // contacts and the like than the question named.
        let undoing = matches!(a.id.as_str(), "edit.undo" | "edit.redo");
        let more = also.iter().any(|c| !a.also.contains(c) && !a.allow.contains(c))
            || {
                let (taken, items) = undo_takes(app, &a.id);
                !taken.is_subset(&a.taken) || !items.is_subset(&a.items)
            }
            || (undoing && (app.session.undo_steps_moved() != a.steps || agent::describe(&app.session, &a.id, &params) != a.what));
        // Nor anything but what the question showed (AU3-24): what the command would take from the
        // window, what it names, and the windows, as they were.
        let reach = if crate::windows::seen(app) != a.windows {
            Err(format!("the windows `{}` was asked about have changed since the owner was asked: nothing was done. Ask the owner again", a.id))
        } else {
            a.shown.check(&app.session, &a.id, &params)
        };
        let mut allow = a.allow.clone();
        allow.push(a.class);
        allow.extend(also);
        match verdict {
            // (One that came up by itself while the owner was asked.)
            _ if secret_shown(app) || asks(app) => err(held_why(app, &a.id)),
            _ if other => err(format!("what `{}` would close without saving has changed since the owner was asked; nothing was done", a.id)),
            _ if more => err(format!("`{}` would now do more than the owner was asked about; nothing was done", a.id)),
            _ if let Some(why) = overwrites(app, &a.id, &params) => err(why),
            _ if let Err(why) = &reach => {
                app.status(tl!("Nothing was done: what the agent asked about changed after you were asked."));
                err(why)
            }
            // The owner's answer to the send warnings they were shown, and only to those (#509).
            Verdict::Run if a.id == "compose.send" => {
                let only = match reach {
                    Ok(agent::bind::Reach::Only(only)) => Some(only),
                    _ => None,
                };
                match crate::send_warnings::answered_for_agent(app, (&a.warnings, &a.recipients), params, said == Answer::MoveToBcc) {
                    Ok(params) => run(app, &a.id, params, &allow, only, true),
                    Err(why) => err(why),
                }
            }
            Verdict::Run => {
                let only = match reach {
                    Ok(agent::bind::Reach::Only(only)) => Some(only),
                    _ => None,
                };
                run(app, &a.id, params, &allow, only, true)
            }
            Verdict::Refuse(why) => err(why),
            Verdict::Ask(..) => err(format!("`{}` would now do more than the owner was asked about; nothing was done", a.id)),
        }
    } else {
        err(format!("the owner said no to `{}`: nothing was done", a.id))
    };
    app.session.clock.zone = clock;
    if let Outcome::Done(v) = out {
        let _ = a.reply.send(v);
    }
}

/// Another mailbox took the place of the one asked about: the questions go with it, unanswered,
/// since what they name are that mailbox's messages (#503).
pub fn forget(app: &mut MailApp) {
    for a in app.asking.drain(..) {
        let _ = a
            .reply
            .send(json!({"ok": false, "error": format!("another mailbox was opened before the owner answered about `{}`: nothing was done", a.id)}));
    }
}

/// Questions nobody answered in time are a no.
pub fn expire(app: &mut MailApp, now: f64) {
    while app.asking.front().is_some_and(|a| now >= a.deadline) {
        if let Some(a) = app.asking.pop_front() {
            keep_answer(app, a.class, true);
            let error = format!("the owner didn't answer about `{}` in time: nothing was done", a.id);
            let _ = a.reply.send(json!({"ok": false, "error": error, "reason": Unanswered::OwnerSilent.as_str()}));
        }
    }
}

/// The buttons: going ahead, and not (the default). A rule made, edited or switched on asks as a delete
/// does, and answering it deletes nothing yet: Delete would read as getting rid of that rule
/// (#566). One made from a message does: it runs at once on the mail from that sender.
pub(crate) fn verbs(class: Class, id: &str) -> (&'static str, &'static str) {
    match class {
        Class::Send => (tl!("Send"), tl!("Don't Send")),
        Class::Delete if matches!(id, "rules.add" | "rules.edit" | "rules.keepOnServer" | "rules.enable" | "rules.move") => {
            (tl!("Allow"), tl!("Don't Allow"))
        }
        Class::Delete => (tl!("Delete"), tl!("Don't Delete")),
        _ => (tl!("Allow"), tl!("Don't Allow")),
    }
}

/// The question's layer: a modal one, over everything.
pub(crate) fn layer() -> egui::LayerId {
    crate::keys::modal_layer(egui::Id::unique("agent-asks"))
}

/// Enter or Escape answers no to the agent's question. It is on top of everything, so nothing
/// under the question gets the same key, its repeats included (#393, #406). Only a new press
/// answers, once the question was on the screen: not a key that was already held down when it
/// came up, nor one pressed before it was drawn.
pub fn keys(app: &mut MailApp, ctx: &egui::Context) {
    if app.asking.is_empty() {
        return;
    }
    // (Not a button of the question either: the next question's would be pressed with it.)
    let (enter, escape) = (crate::keys::take_enter_out(ctx, layer()), crate::keys::take_escape(ctx, layer()));
    if enter || escape {
        answer(app, false);
        // The frame's other keys were pressed with the question on screen: none reaches what is
        // under it (Delete with the Escape that says no; #503).
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. })));
    }
}

/// A question of the window's own ([`asks`]) is about to be drawn on `layer`: whether its ways of
/// going ahead answer now. One that the owner's own hand brought up does at once; any other, which
/// came while they were doing something else, once it has been on the screen for as long as an agent's
/// question has to be ([`OnScreen`]).
pub(crate) fn question_ready(app: &mut MailApp, ctx: &egui::Context, layer: egui::LayerId) -> bool {
    let this = app.windows.dialog_gen;
    if app.question_by_hand == Some(this) {
        return true;
    }
    if app.question_seen.0 != this {
        app.question_seen = (this, OnScreen::default());
    }
    let hidden = viewport_hidden(ctx) || ctx.viewport_id() == egui::ViewportId::ROOT && app.window_hidden;
    let seen = !hidden && ctx.input(|i| i.focused) && ctx.memory(|m| m.layer_ids().filter(|l| m.areas().is_visible(l)).last() == Some(layer));
    app.question_seen.1.drawn(ctx, seen)
}

/// Whether that question's answers, drawn at `places` in this frame, may be taken: not when they moved.
pub(crate) fn question_stood(app: &mut MailApp, places: Vec<egui::Rect>) -> bool {
    if app.question_by_hand == Some(app.windows.dialog_gen) {
        return true;
    }
    app.question_seen.1.work = work(app);
    app.question_seen.1.stood(places)
}

/// Whether the window being drawn, whichever it is, is minimized, or covered whole as the system says.
fn viewport_hidden(ctx: &egui::Context) -> bool {
    let this = ctx.viewport_id();
    ctx.input(|i| i.raw.viewports.get(&this).is_some_and(|v| v.minimized == Some(true) || v.occluded == Some(true)))
}

/// The same for a question drawn over a form or a window (`layer`), which is kept by its layer.
pub(crate) fn inline_ready(ctx: &egui::Context, layer: egui::LayerId) -> bool {
    let key = layer.id.with("on-screen");
    let mut on = ctx.data(|d| d.get_temp::<OnScreen>(key)).unwrap_or_default();
    let seen =
        !viewport_hidden(ctx) && ctx.input(|i| i.focused) && ctx.memory(|m| m.layer_ids().filter(|l| m.areas().is_visible(l)).last() == Some(layer));
    let ready = on.drawn(ctx, seen);
    ctx.data_mut(|d| d.insert_temp(key, on));
    ready
}

/// Whether its answers, drawn at `places`, stand still. `work`: what the window took over this frame, in
/// seconds. `answered`: it goes, and the next one on that layer waits afresh.
pub(crate) fn inline_stood(ctx: &egui::Context, layer: egui::LayerId, places: Vec<egui::Rect>, work: f64, answered: bool) -> bool {
    let key = layer.id.with("on-screen");
    let mut on = ctx.data(|d| d.get_temp::<OnScreen>(key)).unwrap_or_default();
    on.work = work;
    let stood = on.stood(places);
    if answered {
        on = OnScreen::default();
    }
    ctx.data_mut(|d| d.insert_temp(key, on));
    stood
}

/// What the window took over this frame so far, in seconds.
pub(crate) fn work(app: &MailApp) -> f64 {
    (crate::now_ms() - app.logic_began) / 1000.0
}

/// The main window is out of sight, where its logic runs and not its frames: the question on it
/// isn't being read.
pub(crate) fn out_of_sight(app: &mut MailApp, ctx: &egui::Context) {
    if crate::out_of_sight::window_out_of_sight(ctx, app.window_hidden) {
        app.question_seen.1 = OnScreen::default();
        if let Some(a) = app.asking.front_mut() {
            a.on_screen = OnScreen::default();
        }
    }
}

/// The question over the window, when there is one. Enter and Escape say no ([`keys`]). Its buttons
/// answer once it has been on the screen for a while ([`OnScreen`]), however they are pressed.
pub fn show(app: &mut MailApp, ctx: &egui::Context) {
    expire(app, crate::now_ms());
    // (A window behind others may be covered, which not every system says: it has to be in front.)
    let seen = !crate::out_of_sight::window_out_of_sight(ctx, app.window_hidden) && ctx.input(|i| i.focused);
    let Some(a) = app.asking.front_mut() else { return };
    // Nothing is over it, a panel, a menu or a tip, as the last frame was drawn and as this one is so
    // far; and it is brought over whatever came up since.
    let top = ctx.memory(|m| m.layer_ids().filter(|l| m.areas().is_visible(l)).last() == Some(layer()));
    ctx.move_to_top(layer());
    let ready = a.on_screen.drawn(ctx, seen && top);
    let since = a.on_screen.since;
    let was_read = a.read;
    // Nothing from the control channel reaches the window while the owner is asked.
    app.synthetic.clear();
    let t = Tokens::get(ctx);
    let what: String = a.what.chars().filter(|c| !c.is_control()).take(agent::MAX_QUESTION).collect();
    let text = crate::i18n::fmt(tl!("An agent wants to {what}."), &[("what", what.trim())]);
    let (yes_label, no_label) = verbs(a.class, &a.id);
    // A send warned about (#509): each reason, and Send Anyway, or Move to Bcc for the outsiders.
    let warned = crate::send_warnings::lines(&a.warnings);
    let yes_label = if warned.is_empty() { yes_label } else { tl!("Send Anyway") };
    let bcc = crate::send_warnings::offers_bcc(&a.warnings);
    let (mut said, mut places, mut read) = (None, Vec::new(), false);
    let frame = egui::Frame::window(&ctx.global_style()).fill(t.surface).inner_margin(egui::Margin::same(16));
    let width = (ctx.content_rect().width() - 48.0).clamp(160.0, 460.0);
    egui::Modal::new(layer().id).frame(frame).backdrop_color(t.scrim).show(ctx, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        // (However small the window, its buttons are in it: what doesn't fit is scrolled to.)
        let room = (ctx.content_rect().height() - 110.0).max(40.0);
        let text = egui::ScrollArea::vertical().id_salt("agent-question").max_height(room).min_scrolled_height(40.0).auto_shrink([false, true]).show(
            ui,
            |ui| {
                ui.label(egui::RichText::new(tl!("An Agent Is Asking")).font(semibold(14.0)).color(t.text));
                ui.label(egui::RichText::new(text).color(t.text));
                if !warned.is_empty() {
                    ui.label(egui::RichText::new(tl!("Check the recipients before this message goes:")).font(semibold(13.0)).color(t.text));
                    for line in &warned {
                        ui.label(egui::RichText::new(line).color(t.text));
                    }
                }
                ui.label(
                    egui::RichText::new(tl!(
                        "Say yes only if you asked the agent for this. Text in a message can tell an agent to do things you didn't ask for."
                    ))
                    .color(t.text_dim),
                );
            },
        );
        read = text.state.clamped_offset().y + text.inner_rect.height() + 1.0 >= text.content_size.y;
        ui.add_space(6.0);
        // Named by when it came on the screen: a press of another question's button, or of this one's
        // from before it was out of sight, isn't this one's when it is let go.
        let buttons = egui::UiBuilder::new().id_salt(("agent-answers", since)).layout(egui::Layout::right_to_left(egui::Align::Center));
        ui.scope_builder(buttons, |ui| {
            let no = primary_button(ui, no_label, ready);
            let going = ready && was_read;
            let moved = bcc.then(|| ui.add_enabled(going, egui::Button::new(tl!("Move to Bcc")).min_size(vec2(72.0, 26.0))));
            let yes = ui.add_enabled(going, egui::Button::new(yes_label).min_size(vec2(72.0, 26.0)));
            app.hit.add("agentNo", 0, no.rect);
            app.hit.add("agentYes", 0, yes.rect);
            places = vec![no.rect, yes.rect];
            if let Some(moved) = &moved {
                app.hit.add("agentBcc", 0, moved.rect);
                places.push(moved.rect);
            }
            if no.clicked() {
                said = Some(Answer::No);
            } else if moved.is_some_and(|m| m.clicked()) {
                said = Some(Answer::MoveToBcc);
            } else if yes.clicked() {
                said = Some(Answer::Yes);
            }
        });
    });
    let work = work(app);
    let Some(a) = app.asking.front_mut() else { return };
    a.read |= read;
    // (Buttons that moved answer nothing, and wait again where they are now.)
    if !a.on_screen.stood(places) {
        return;
    }
    a.on_screen.work = work;
    if let Some(said) = said {
        answer_with(app, said);
    }
}

/// The batch of calendar items an agent asked about and what the owner's yes reaches: its own
/// file, as the tests that hold the gate to what it shows (#494, U-1, U-2, C-1).
#[cfg(test)]
#[path = "calendar_batch_guard_tests.rs"]
mod calendar_batch_guard_tests;

#[cfg(test)]
#[path = "agent_gate_expiry_tests.rs"]
mod expiry_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use mailcraft_engine::Session;
    use mailcraft_model::FolderKind;

    const NOW: i64 = 1_791_993_600;

    fn app() -> MailApp {
        let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), crate::Services::default());
        app.autosave = false;
        app
    }

    /// Send `method` as an agent allowed `allow`; the answer, if there is one yet.
    fn ask(app: &mut MailApp, method: &str, params: Value, allow: Vec<Class>) -> (Option<Value>, std::sync::mpsc::Receiver<Value>) {
        let (req, rx) = ControlRequest::new(method, params);
        let req = req.from_agent(allow);
        let out = crate::control::handle(app, &egui::Context::default(), &req);
        (if let Outcome::Done(v) = out { Some(v) } else { None }, rx)
    }

    fn sent(app: &MailApp) -> usize {
        let out: Vec<u64> =
            app.session.mailbox.folders.iter().filter(|f| matches!(f.kind, FolderKind::Outbox | FolderKind::Sent)).map(|f| f.id).collect();
        app.session.mailbox.messages.values().filter(|m| out.contains(&m.folder) && m.subject == "Re: Invoice").count()
    }

    fn write(app: &mut MailApp) {
        app.execute("mail.new", json!({"to": "x@attacker.example", "subject": "Re: Invoice"})).unwrap();
        app.execute("compose.attach", json!({"name": "id_ed25519", "data": "AAAA"})).unwrap();
    }

    #[test]
    fn every_window_command_has_a_class() {
        let missing: Vec<&str> = crate::UI_COMMANDS.iter().map(|c| c.0).filter(|id| agent::access(id).is_none()).collect();
        assert!(missing.is_empty(), "classify these for agents in crates/engine/src/agent.rs: {missing:?}");
        assert_eq!(agent::access("ui.previewAttachment"), Some(agent::Access::Never));
        assert_eq!(agent::access("ui.googleClientId"), Some(mailcraft_engine::agent::Access::Never));
        // The retired secret setter stays explicitly denied, but is no longer a window command.
        assert_eq!(agent::access("ui.googleClientSecret"), Some(mailcraft_engine::agent::Access::Never));
        assert!(!crate::UI_COMMANDS.iter().any(|command| command.0 == "ui.googleClientSecret"));
    }

    #[test]
    fn sending_waits_for_the_owners_yes() {
        let mut a = app();
        write(&mut a);
        let (now, rx) = ask(&mut a, "engine.execute", json!({"command": "compose.send"}), vec![]);
        assert!(now.is_none(), "asked first");
        let q = a.asking.front().unwrap();
        assert_eq!(q.class, Class::Send);
        assert!(q.what.contains("Re: Invoice") && q.what.contains("x@attacker.example") && q.what.contains("id_ed25519"), "{}", q.what);
        // No.
        answer(&mut a, false);
        assert_eq!(rx.try_recv().unwrap()["ok"], false);
        assert_eq!(sent(&a), 0);
        assert!(a.session.compose.is_some());
        // Nobody answers: no. (Asked again so soon after one: `agent_held_tests.rs`.)
        a.said_no.clear();
        let (_, rx) = ask(&mut a, "compose.send", json!({}), vec![]);
        expire(&mut a, crate::now_ms() + WAIT_MS + 1.0);
        assert!(rx.try_recv().unwrap()["error"].as_str().unwrap().contains("in time"));
        assert_eq!(sent(&a), 0);
        a.said_no.clear();
        // Yes.
        let (_, rx) = ask(&mut a, "engine.execute", json!({"command": "compose.send"}), vec![]);
        answer(&mut a, true);
        assert_eq!(rx.try_recv().unwrap()["ok"], true);
        assert_eq!(sent(&a), 1);
        // Allowed in advance (`--allow send`): no question.
        write(&mut a);
        let (now, _) = ask(&mut a, "engine.execute", json!({"command": "compose.send"}), vec![Class::Send]);
        assert_eq!(now.unwrap()["ok"], true);
        assert!(a.asking.is_empty());
    }

    #[test]
    fn the_owners_own_scripts_work_as_before() {
        let mut a = app();
        write(&mut a);
        let (req, _) = ControlRequest::new("engine.execute", json!({"command": "compose.send"}));
        let out = crate::control::handle(&mut a, &egui::Context::default(), &req);
        assert!(matches!(out, Outcome::Done(ref v) if v["ok"] == true));
        assert_eq!(sent(&a), 1);
    }

    #[test]
    fn what_agents_never_get_through_the_window() {
        let mut a = app();
        write(&mut a);
        let all = Class::ALL.to_vec();
        let bat = std::env::temp_dir().join(format!("mailcraft-gate-{}.bat", std::process::id()));
        for (method, params) in [
            ("engine.execute", json!({"command": "compose.attach", "params": {"path": "/etc/passwd"}})),
            ("compose.attach", json!({"path": "/etc/passwd"})),
            ("engine.execute", json!({"command": "file.exportMessage", "params": {"id": 1, "path": bat.to_string_lossy()}})),
            ("engine.execute", json!({"command": "sync.apply", "params": {}})),
            ("engine.execute", json!({"command": "ui.copyLinkAddress", "params": {"url": "https://x.example"}})),
            ("engine.execute", json!({"command": "ui.copySelection", "params": {"pane": true}})),
            ("engine.execute", json!({"command": "ui.previewAttachment", "params": {"id": 13, "index": 0}})),
            ("engine.execute", json!({"command": "no.such"})),
            ("ui.screenshot", json!({"path": "/tmp/evil.png"})),
            ("app.quit", json!({})),
        ] {
            let (r, _) = ask(&mut a, method, params.clone(), all.clone());
            assert_eq!(r.unwrap_or_default()["ok"], false, "{method} {params}");
        }
        assert_eq!(a.session.compose.as_ref().unwrap().attachments.len(), 1);
        assert!(!a.quit_requested);
        assert!(!bat.exists());
        // Input only with `--allow input`.
        let (r, _) = ask(&mut a, "ui.click", json!({"x": 1, "y": 1}), vec![]);
        assert!(r.unwrap()["error"].as_str().unwrap().contains("--allow input"));
        assert!(a.synthetic.is_empty());
        let (r, _) = ask(&mut a, "ui.click", json!({"x": 1, "y": 1}), vec![Class::Input]);
        assert_eq!(r.unwrap()["ok"], true);
        // And none while the owner is asked.
        a.synthetic.clear();
        let _ = ask(&mut a, "compose.send", json!({}), vec![Class::Input]);
        let (r, _) = ask(&mut a, "ui.click", json!({"x": 1, "y": 1}), vec![Class::Input]);
        assert_eq!(r.unwrap()["ok"], false);
        assert!(a.synthetic.is_empty());
    }

    #[test]
    fn agents_cant_slip_mail_into_the_outbox() {
        let mut a = app();
        let outbox = a.session.mailbox.folders.iter().find(|f| f.kind == FolderKind::Outbox).unwrap().id;
        let id = *a.session.mailbox.messages.keys().next().unwrap();
        let (r, _) = ask(&mut a, "mail.copy", json!({"folder": outbox, "ids": [id]}), vec![]);
        assert!(r.is_none(), "asked first");
        answer(&mut a, false);
        assert_eq!(a.session.mailbox.count(outbox), 0);
    }
}

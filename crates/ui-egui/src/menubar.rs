// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The menus of the macOS menu bar (#253), as data: which commands each menu holds, in what
//! order, with the label and ⌘ key each shows and whether it can run now. The desktop app
//! (`apps/mailcraft/src/menubar.rs`, macOS only) turns this into native menus and hands the item
//! chosen back to [`run`]; nothing here touches the operating system, so the table is tested on
//! every platform.
//!
//! Every item is a command from the registry, run by id as the ribbon runs it (`MailApp::run`),
//! labelled with the registry's own label. An item does what its key does in the window, and only
//! when the key would: the same id (Search focuses the search box, Send/Receive is the host's),
//! nothing of another module than the one in front, and nothing while File or a dialog is open
//! (`crate::keys` decides all three for both). While a window of its own has the keyboard, an item
//! acts on that window or is greyed ([`for_focus`], #2937): never on the main window's selection.
//! The Edit menu's Undo, Redo, Cut, Copy, Paste and
//! Select All are not commands: they are the key presses a text field already understands, so
//! they work in whatever has the focus, the message being written included.
//!
//! A menu item's key is a key equivalent: AppKit takes the key press before the window sees it.
//! So a key is shown only where the item may have it: never one a text field needs for editing
//! (⌘A, ⌘C, ⌘X, ⌘V, ⌘Z, ⌘Y) or ⌘Q, W, H and M, which the system's own items have; and never a key
//! without ⌘ (Delete, Escape, the arrows), which a text field needs as well. Those items still
//! work with their keys, as before: the window handles them. The keys are those of the key set in
//! force (#2833). One that a command on a message being written shares with another command goes to
//! the first while a message is being written, and to the other otherwise ([`shared_keys`]): ⌘F is
//! Find's, then Forward's.

use std::collections::HashSet;

use egui::{Event, Key, Modifiers, ViewportId};
use mailcraft_engine::{CommandSpec, Module};
use mailcraft_model::Id;
use serde_json::Value;

use crate::{MailApp, keys};

/// A key equivalent: ⌘ and the key, with ⇧ and ⌥ where named. `key` is one letter or digit
/// (upper case), `Enter` or `,`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

impl Chord {
    fn new(shift: bool, alt: bool, key: &str) -> Self {
        Chord { shift, alt, key: key.to_string() }
    }
}

/// What an item does.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A command of the registry (or a `ui.*` command), with its params as JSON.
    Command { id: &'static str, params: &'static str },
    /// Mark the message in a focused native reading window.
    MarkMessage { message: Id, read: bool },
    /// A command of a focused native reading window's own action row (Reply, Delete, Flag…),
    /// which that window runs on its message as its button does.
    WindowCommand { window: u64, command: &'static str },
    /// A command on a message being written, for that message only: the one in the window that
    /// had the keyboard in the frame it was chosen, run with its id as `compose`, so that it never
    /// falls to another message being written (#2937).
    Compose { id: &'static str, compose: u64 },
    /// One of the Edit menu's standard items.
    Edit(EditKey),
}

/// The Edit menu's standard items, which act on the focused text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKey {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// An item of the menus that is not only a registry command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Own {
    Edit(EditKey),
    Info,
    Options,
    About,
    HelpTab,
    Settings,
}

impl Own {
    fn label(self) -> &'static str {
        match self {
            Own::Edit(EditKey::Undo) => "Undo",
            Own::Edit(EditKey::Redo) => "Redo",
            Own::Edit(EditKey::Cut) => "Cut",
            Own::Edit(EditKey::Copy) => "Copy",
            Own::Edit(EditKey::Paste) => "Paste",
            Own::Edit(EditKey::SelectAll) => "Select All",
            Own::Info => "Info",
            Own::Options => "Options",
            Own::About => "About MailCraft",
            Own::HelpTab => "Help",
            Own::Settings => "Settings…",
        }
    }

    fn action(self) -> Action {
        match self {
            Own::Edit(k) => Action::Edit(k),
            Own::Info => Action::Command { id: "ui.backstage", params: r#"{"value": true, "page": "info"}"# },
            Own::Options | Own::Settings => Action::Command { id: "ui.backstage", params: r#"{"value": true, "page": "options"}"# },
            Own::About => Action::Command { id: "ui.backstage", params: r#"{"value": true, "page": "about"}"# },
            Own::HelpTab => Action::Command { id: "ui.tab", params: r#"{"tab": "Help"}"# },
        }
    }

    fn chord(self) -> Option<Chord> {
        Some(match self {
            Own::Edit(EditKey::Undo) => Chord::new(false, false, "Z"),
            Own::Edit(EditKey::Redo) => Chord::new(true, false, "Z"),
            Own::Edit(EditKey::Cut) => Chord::new(false, false, "X"),
            Own::Edit(EditKey::Copy) => Chord::new(false, false, "C"),
            Own::Edit(EditKey::Paste) => Chord::new(false, false, "V"),
            Own::Edit(EditKey::SelectAll) => Chord::new(false, false, "A"),
            Own::Settings => Chord::new(false, false, ","),
            _ => return None,
        })
    }
}

/// One line of a menu's table.
#[derive(Clone, Copy)]
enum Row {
    /// A command of the registry.
    Cmd(&'static str),
    Own(Own),
    Sep,
}

use Row::{Cmd, Own as O, Sep};

const FILE: &[Row] = &[
    Cmd("mail.new"),
    Cmd("calendar.new"),
    Cmd("calendar.newMeeting"),
    Cmd("people.new"),
    Cmd("tasks.new"),
    Sep,
    Cmd("file.new"),
    Cmd("file.open"),
    Cmd("file.save"),
    Cmd("file.saveAs"),
    Sep,
    Cmd("file.print"),
    Cmd("file.saveAsPdf"),
    Sep,
    Cmd("file.import"),
    Cmd("file.exportMessage"),
    Cmd("file.exportFolder"),
    Cmd("file.exportCalendar"),
    Cmd("file.exportContacts"),
    Sep,
    Cmd("account.add"),
    O(Own::Info),
    O(Own::Options),
];

const EDIT: &[Row] = &[
    O(Own::Edit(EditKey::Undo)),
    O(Own::Edit(EditKey::Redo)),
    Sep,
    O(Own::Edit(EditKey::Cut)),
    O(Own::Edit(EditKey::Copy)),
    O(Own::Edit(EditKey::Paste)),
    O(Own::Edit(EditKey::SelectAll)),
    Sep,
    Cmd("edit.find"),
    Cmd("view.search"),
    Cmd("view.clearSearch"),
];

const VIEW: &[Row] = &[
    Cmd("view.mail"),
    Cmd("view.calendar"),
    Cmd("view.people"),
    Cmd("view.tasks"),
    Cmd("view.folders"),
    Sep,
    Cmd("view.readingPane"),
    Cmd("view.folderPane"),
    Cmd("view.conversations"),
    Cmd("view.reverseSort"),
    Sep,
    Cmd("view.day"),
    Cmd("view.workWeek"),
    Cmd("view.week"),
    Cmd("view.month"),
    Cmd("view.today"),
    Cmd("view.goToDate"),
    Sep,
    Cmd("view.newWindow"),
    Cmd("view.reminders"),
    Cmd("view.reset"),
];

const FOLDER: &[Row] = &[
    Cmd("folder.new"),
    Cmd("folder.rename"),
    Cmd("folder.move"),
    Cmd("folder.delete"),
    Cmd("folder.favorite"),
    Sep,
    Cmd("folder.select"),
    Cmd("folder.empty"),
    Cmd("mail.markAllRead"),
    Cmd("rules.run"),
    Cmd("mail.removeImportedDuplicates"),
    Cmd("folder.properties"),
    Sep,
    Cmd("sync.request"),
];

const MESSAGE: &[Row] = &[
    Cmd("mail.reply"),
    Cmd("mail.replyAll"),
    Cmd("mail.replyAndDelete"),
    Cmd("mail.forward"),
    Cmd("mail.forwardAsAttachment"),
    Cmd("mail.viewSource"),
    Sep,
    Cmd("mail.delete"),
    Cmd("mail.archive"),
    Cmd("mail.move"),
    Cmd("mail.copy"),
    Cmd("mail.resend"),
    Sep,
    Cmd("mail.markRead"),
    Cmd("mail.markUnread"),
    Cmd("mail.toggleFlag"),
    Cmd("mail.clearFlag"),
    Cmd("mail.complete"),
    Cmd("mail.categorize"),
    Cmd("mail.pin"),
    Sep,
    Cmd("mail.junk"),
    Cmd("mail.notJunk"),
    Cmd("junk.blockSender"),
    Cmd("junk.neverBlockSender"),
    Cmd("junk.neverBlockDomain"),
    Cmd("junk.list"),
    Sep,
    Cmd("compose.send"),
    Cmd("compose.saveDraft"),
    Cmd("compose.attach"),
    Cmd("compose.attachItem"),
    Cmd("insert.businessCard"),
    Cmd("compose.checkNames"),
];

const HELP: &[Row] = &[O(Own::HelpTab), O(Own::About)];

/// The menus between the app menu and Window, with their tables.
const TABLES: &[(Menu, &[Row])] = &[(Menu::File, FILE), (Menu::Edit, EDIT), (Menu::View, VIEW), (Menu::Folder, FOLDER), (Menu::Message, MESSAGE)];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    File,
    Edit,
    View,
    Folder,
    Message,
}

impl Menu {
    fn title(self) -> &'static str {
        match self {
            Menu::File => "File",
            Menu::Edit => "Edit",
            Menu::View => "View",
            Menu::Folder => "Folder",
            Menu::Message => "Message",
        }
    }
}

/// One item of a menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub chord: Option<Chord>,
    pub action: Action,
}

/// A line of a menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Item(Item),
    Separator,
}

/// A menu of the menu bar.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuBlock {
    pub title: String,
    pub entries: Vec<Entry>,
}

/// The title of the Window menu, which the host fills with the system's own items.
pub fn window_title() -> String {
    tl!("Window").to_string()
}

/// The items the app menu has besides the system's own (About, Hide, Quit).
pub fn app_items() -> Vec<Item> {
    vec![item(Own::Settings)]
}

/// The tray menu's labels, translated with the interface.
pub fn tray_text() -> (String, String, String) {
    (tl!("Show MailCraft").to_string(), tl!("Send/Receive All Folders").to_string(), tl!("Quit MailCraft").to_string())
}

/// The words of the app menu and the Window menu, whose items the system provides.
pub struct AppText {
    pub about: String,
    pub hide: String,
    pub quit: String,
    pub minimize: String,
    pub zoom: String,
}

pub fn app_text() -> AppText {
    AppText {
        about: tl!("About MailCraft").to_string(),
        hide: tl!("Hide MailCraft").to_string(),
        quit: tl!("Quit MailCraft").to_string(),
        minimize: tl!("Minimize").to_string(),
        zoom: tl!("Zoom").to_string(),
    }
}

fn item(own: Own) -> Item {
    Item { label: tl!(own.label()).to_string(), chord: own.chord(), action: own.action() }
}

/// The key a registry shortcut (`Mod+Shift+R`, `Delete / Mod+D`) gives an item, when it may have
/// one (see the module's text).
pub fn chord(shortcut: &str) -> Option<Chord> {
    shortcut.split(" / ").find_map(|alternative| {
        let mut parts: Vec<&str> = alternative.split('+').collect();
        let key = parts.pop()?;
        if parts.first() != Some(&"Mod") {
            return None;
        }
        let (mut shift, mut alt) = (false, false);
        for modifier in parts.iter().skip(1) {
            match *modifier {
                "Shift" => shift = true,
                "Alt" => alt = true,
                _ => return None,
            }
        }
        let mut chars = key.chars();
        let single = matches!((chars.next(), chars.next()), (Some(c), None) if c.is_ascii_alphanumeric());
        if !single && key != "Enter" {
            return None;
        }
        // The keys a text field, or the system's own items, have.
        if !alt && matches!(key, "A" | "C" | "X" | "V" | "Z" | "Y" | "Q" | "W" | "H" | "M") {
            return None;
        }
        Some(Chord::new(shift, alt, key))
    })
}

/// The menus after the app menu: File, Edit, View, Folder, Message, and Help last. Window (the
/// system's items) goes between Message and Help ([`window_title`]). A command the registry
/// doesn't have is left out.
pub fn menus(app: &MailApp) -> Vec<MenuBlock> {
    let mut taken: HashSet<Chord> = HashSet::new();
    // (A command on a message being written has a key it shares only while one is written.)
    let waits: Vec<&'static str> = shared(app).into_iter().map(|s| s.writing).collect();
    let mut blocks: Vec<MenuBlock> = TABLES.iter().map(|(menu, rows)| block(app, tl!(menu.title()), rows, &waits, &mut taken)).collect();
    blocks.push(block(app, tl!("Help"), HELP, &waits, &mut taken));
    blocks
}

fn block(app: &MailApp, title: &str, rows: &[Row], waits: &[&str], taken: &mut HashSet<Chord>) -> MenuBlock {
    let mut entries: Vec<Entry> = Vec::new();
    for row in rows {
        let found = match row {
            Row::Sep => {
                // (Never first, never twice in a row.)
                if !matches!(entries.last(), None | Some(Entry::Separator)) {
                    entries.push(Entry::Separator);
                }
                continue;
            }
            Row::Own(own) => Some(item(*own)),
            Row::Cmd(id) => app.session.registry.get(id).map(|spec| Item {
                label: tl!(spec.label).to_string(),
                chord: chord(app.session.key_set().of(spec)).filter(|_| !waits.contains(id)),
                action: Action::Command { id: spec.id, params: "{}" },
            }),
        };
        if let Some(mut it) = found {
            // A key goes to one item: the first to ask for it.
            if let Some(c) = it.chord.take() {
                it.chord = taken.insert(c.clone()).then_some(c);
            }
            entries.push(Entry::Item(it));
        }
    }
    while matches!(entries.last(), Some(Entry::Separator)) {
        entries.pop();
    }
    MenuBlock { title: title.to_string(), entries }
}

/// A key two items have in turn: `writing`'s while a message is being written, `other`'s otherwise.
struct Shared {
    writing: &'static str,
    other: &'static str,
    key: Chord,
}

/// The keys of the menus that a command on a message being written shares with one that isn't, in
/// the key set in force. (Of several commands of a kind with one key, the first in the menus.)
fn shared(app: &MailApp) -> Vec<Shared> {
    let keys = app.session.key_set();
    let commands = TABLES.iter().flat_map(|(_, rows)| rows.iter()).filter_map(|row| match row {
        Row::Cmd(id) => app.session.registry.get(id),
        _ => None,
    });
    let keyed: Vec<(&CommandSpec, Chord)> = commands.filter_map(|c| Some((c, chord(keys.of(c))?))).collect();
    let mut found: Vec<Shared> = Vec::new();
    for (writing, key) in keyed.iter().filter(|(c, _)| c.writing) {
        if let Some((other, _)) = keyed.iter().find(|(c, k)| !c.writing && k == key)
            && !found.iter().any(|s| s.key == *key)
        {
            found.push(Shared { writing: writing.id, other: other.id, key: key.clone() });
        }
    }
    found
}

/// The items that share a key and the key each has now, for each such key the one without it
/// first. As in the window ([`keys::resolve`]), it is that of the command on the message being
/// written while the window with the keyboard writes one, and the other's otherwise (#3376). `None`
/// while no window reports the keyboard (another program is in front): the items stay as they are.
pub fn shared_keys(app: &MailApp, ctx: &egui::Context) -> Option<Vec<(&'static str, Option<Chord>)>> {
    if !ctx.embed_viewports() && !ctx.input(|i| i.raw.viewports.values().any(|v| v.focused == Some(true))) {
        return None;
    }
    let writes = writes_here(app, ctx).is_some();
    Some(
        shared(app)
            .into_iter()
            .flat_map(|s| {
                let (has, hasnt) = if writes { (s.writing, s.other) } else { (s.other, s.writing) };
                [(hasnt, None), (has, Some(s.key))]
            })
            .collect(),
    )
}

/// The window with the keyboard this frame, as the main window and the others report it: whether
/// the main one has it (`None`: it doesn't say), and the other one that has.
fn keyboard(ctx: &egui::Context) -> (Option<bool>, Option<ViewportId>) {
    ctx.input(|i| {
        let viewports = &i.raw.viewports;
        let main = viewports.get(&ViewportId::ROOT).and_then(|info| info.focused);
        let child = viewports.iter().find_map(|(&id, info)| (id != ViewportId::ROOT && info.focused == Some(true)).then_some(id));
        (main, child)
    })
}

/// The message being written in the window that has the keyboard this frame (embedded viewports:
/// the remembered focus, a frame behind). The reading pane's is there in Mail only.
fn writes_here(app: &MailApp, ctx: &egui::Context) -> Option<u64> {
    let (main, child) = keyboard(ctx);
    let here = if ctx.embed_viewports() {
        crate::windows::compose_window::target(app)
    } else if main == Some(true) {
        crate::windows::compose_window::pane_compose(app)
    } else {
        child.and_then(|viewport| crate::windows::compose_in_viewport(app, viewport))
    };
    here.filter(|c| app.session.view.module == Module::Mail || app.windows.of_compose(*c).is_some())
}

/// Commands without `CommandSpec::selection` that still take the folder or message in view in the
/// main window by default.
const MAIN_VIEW: &[&str] = &[
    "file.print",
    "file.saveAsPdf",
    "file.exportMessage",
    "file.exportFolder",
    "file.import",
    "junk.list",
    "folder.new",
    "folder.favorite",
    "folder.properties",
    "mail.markAllRead",
    "rules.run",
];

/// Resolve a command against the focus reported for this frame. The native menu is pumped before
/// the window updates its remembered focus. For a window of its own that has the keyboard
/// (#2937): a message window runs the commands of its own action row on its message (Mark as Read
/// and Unread too); a command that takes a selection, a folder in view or a message being written
/// acts on the main window or its reading pane, so it is greyed there. A command on a message
/// being written, from any window, becomes [`Action::Compose`] for the message of the window that
/// has the keyboard this frame (the reading pane's, for the main window), and only while that one
/// is current; otherwise, or when where the keyboard is isn't known, it is greyed. Under
/// `ctx.embed_viewports()` there is one window and the keyboard isn't reported per window, so
/// the remembered focus is used, which is a frame behind. The commands that take neither run as
/// from the main window. When the main window reports no keyboard and no other window reports it
/// either (the keyboard is moving between windows), the destination is unknown: it is treated as
/// a window of its own that is none of those, so what could act on the wrong window is greyed.
pub fn for_focus(app: &MailApp, ctx: &egui::Context, action: &Action) -> Option<Action> {
    let Action::Command { id, .. } = action else { return Some(action.clone()) };
    let (main, child) = keyboard(ctx);
    // A command on a message being written acts only on the one in the window that has the
    // keyboard this frame (embedded viewports: the remembered focus, a frame behind), and only
    // while it is current: the engine would otherwise take the current one, perhaps a message in
    // a window behind (#2937). Where the keyboard is isn't known: greyed.
    if let Some(run) = keys::window_command(app, id)
        && app.session.registry.get(run).is_some_and(|spec| spec.writing)
    {
        let compose = writes_here(app, ctx).filter(|c| app.session.compose_id() == Some(*c))?;
        return Some(Action::Compose { id: run, compose });
    }
    if main == Some(true) || (main.is_none() && child.is_none()) {
        return Some(action.clone());
    }
    if matches!(*id, "mail.markRead" | "mail.markUnread") {
        let message = child.and_then(|viewport| crate::windows::message_in_viewport(app, viewport))?;
        return Some(Action::MarkMessage { message, read: *id == "mail.markRead" });
    }
    if let Some(viewport) = child
        && let Some((window, command)) = crate::windows::own_command(app, viewport, id)
    {
        return Some(Action::WindowCommand { window, command });
    }
    let main_only = MAIN_VIEW.contains(id) || app.session.registry.get(id).is_some_and(|spec| spec.selection || spec.writing);
    (!main_only).then(|| action.clone())
}

/// Whether the item can be chosen now: a command when the window would run it for its key
/// ([`keys::takes_commands`], [`keys::window_command`]: not while File or a dialog is open, not a
/// command of another module than the one in front) and it can run. The Edit menu's items always
/// can: the text field that has the focus decides what they do.
pub fn enabled(app: &MailApp, action: &Action) -> bool {
    match action {
        Action::Command { id, .. } => {
            keys::takes_commands(app)
                && keys::window_command(app, id).is_some_and(|run| app.enabled(run) && crate::windows::compose_window::acts_here(app, run))
        }

        Action::WindowCommand { window, .. } => keys::takes_commands(app) && crate::windows::is_open(app, *window),
        Action::Compose { id, compose } => {
            keys::takes_commands(app) && keys::window_command(app, id) == Some(*id) && app.session.compose_id() == Some(*compose) && app.enabled(id)
        }
        Action::MarkMessage { message, .. } => !app.is_opening() && keys::takes_commands(app) && app.session.mailbox.message(*message).is_some(),
        Action::Edit(_) => true,
    }
}

/// Choose an item: a command runs as its key does in the window (the same id: Search focuses the
/// search box, Send/Receive is the host's), as the ribbon runs it (a failure shows in the status
/// bar); an Edit item becomes the input a text field takes on its next frame, in the window that has the
/// keyboard. `clipboard_text` is asked for only by Paste.
pub fn run(app: &mut MailApp, action: &Action, clipboard_text: impl FnOnce() -> String) {
    // A choice that arrives late is checked again.
    if !enabled(app, action) {
        return;
    }
    match action {
        Action::Command { id, params } => {
            let Some(id) = keys::window_command(app, id) else { return };
            let params = serde_json::from_str::<Value>(params).ok().filter(Value::is_object).unwrap_or_else(|| serde_json::json!({}));
            let _ = app.run(id, params);
        }
        Action::Compose { id, compose } => {
            // Only `{"compose": id}` goes: an item's own params are dropped (none has any today).
            let _ = app.run(id, serde_json::json!({"compose": compose}));
        }
        Action::WindowCommand { window, command } => crate::windows::ask_from_menu(app, *window, command),
        Action::MarkMessage { message, read } => {
            let id = if *read { "mail.markRead" } else { "mail.markUnread" };
            let _ = app.run(id, serde_json::json!({"id": message}));
        }
        Action::Edit(key) => {
            // ⌘ as the window reports it on macOS.
            let cmd = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
            let press = |key: Key, modifiers: Modifiers| {
                vec![
                    Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers },
                    Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers },
                ]
            };
            let events: Vec<Event> = match key {
                EditKey::Cut => vec![Event::Cut],
                EditKey::Copy => vec![Event::Copy],
                EditKey::Paste => vec![Event::Paste(clipboard_text())],
                EditKey::Undo => press(Key::Z, cmd),
                EditKey::Redo => press(Key::Z, Modifiers { shift: true, ..cmd }),
                EditKey::SelectAll => press(Key::A, cmd),
            };
            // For the window with the keyboard, the main one or one of its own (#1500). (Bounded:
            // the queue is drained a frame at a time.)
            if app.edit_keys.len() < 64 {
                app.edit_keys.extend(events);
            }
        }
    }
}

#[cfg(test)]
mod tests;

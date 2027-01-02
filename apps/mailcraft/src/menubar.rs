// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The macOS menu bar (#253): the app menu, then File, Edit, View, Folder, Message, Window and
//! Help, made with `muda` from the table in `mailcraft_ui_egui::menubar`. Every item is a command
//! of the registry, run by id as the ribbon runs it; this file only turns the table into native
//! menus, keeps them enabled as the commands are, and hands what is chosen back to the table's
//! `run`. Quit asks first, as the close button does (`quit.rs`).
//!
//! muda's events arrive on the main thread; the handler only queues the item's id and asks for a
//! frame, and [`MenuBar::pump`] runs them in `eframe::App::logic`, on the UI thread. An id that
//! isn't one of ours is ignored.

use std::sync::mpsc::{Receiver, channel};

use egui::Context;
use mailcraft_ui_egui::MailApp;
use mailcraft_ui_egui::i18n::{self, Lang};
use mailcraft_ui_egui::menubar::{self, Action, Chord, Entry, Item};
use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};

/// An item's id is this and its place in [`MenuBar::items`].
const ID_PREFIX: &str = "mailcraft.menu.";
/// The most events taken in one frame.
const PER_FRAME: usize = 32;

const LETTERS: [Code; 26] = [
    Code::KeyA,
    Code::KeyB,
    Code::KeyC,
    Code::KeyD,
    Code::KeyE,
    Code::KeyF,
    Code::KeyG,
    Code::KeyH,
    Code::KeyI,
    Code::KeyJ,
    Code::KeyK,
    Code::KeyL,
    Code::KeyM,
    Code::KeyN,
    Code::KeyO,
    Code::KeyP,
    Code::KeyQ,
    Code::KeyR,
    Code::KeyS,
    Code::KeyT,
    Code::KeyU,
    Code::KeyV,
    Code::KeyW,
    Code::KeyX,
    Code::KeyY,
    Code::KeyZ,
];
const DIGITS: [Code; 10] =
    [Code::Digit0, Code::Digit1, Code::Digit2, Code::Digit3, Code::Digit4, Code::Digit5, Code::Digit6, Code::Digit7, Code::Digit8, Code::Digit9];

/// The menu bar and what it needs between frames.
pub struct MenuBar {
    /// The installed menu: muda's items must outlive the native menu that shows them.
    _menu: Menu,
    /// Every item that runs something.
    items: Vec<Native>,
    events: Receiver<String>,
    lang: Lang,
}

/// Make the menu bar and put it in place of winit's menu. Call once, from the eframe creator
/// (winit builds its own menu before that and would replace one made earlier).
pub fn install(ctx: &Context, app: &MailApp) -> Result<MenuBar, Box<dyn std::error::Error + Send + Sync>> {
    let (tx, events) = channel::<String>();
    let ctx = ctx.clone();
    let built = build(app)?;
    built.put();
    let Built { menu, items, .. } = built;
    // One window, no tabs: AppKit would otherwise add Show Tab Bar and Show All Tabs to the menus,
    // greyed. (Called on the main thread, from the eframe creator; elsewhere it is left alone.)
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        objc2_app_kit::NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
    }
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        // Quit asks the window to close, so a message being written is asked about first.
        if !crate::tray::on_menu_event(&ctx, event.id.as_ref()) && !crate::quit::on_menu_event(&ctx, event.id.as_ref()) {
            let _ = tx.send(event.id.as_ref().to_string());
        }
        ctx.request_repaint();
    })));
    Ok(MenuBar { _menu: menu, items, events, lang: i18n::current() })
}

impl MenuBar {
    /// Once a frame, from `logic`: take the items chosen and run them, and keep each item
    /// enabled as its command is.
    pub fn pump(&mut self, app: &mut MailApp, ctx: &Context) {
        if i18n::current() != self.lang {
            self.lang = i18n::current();
            match build(app) {
                Ok(built) => {
                    built.put();
                    self._menu = built.menu;
                    self.items = built.items;
                }
                Err(e) => log::warn!("the menu bar couldn't be made again in the new language: {e}"),
            }
        }
        for id in self.events.try_iter().take(PER_FRAME) {
            let action = id.strip_prefix(ID_PREFIX).and_then(|n| n.parse::<usize>().ok()).and_then(|n| self.items.get(n)).map(|n| n.action.clone());
            let Some(action) = action else { continue };
            if let Some(action) = menubar::for_focus(app, ctx, &action)
                && menubar::enabled(app, &action)
            {
                menubar::run(app, &action, clipboard_text);
                ctx.request_repaint();
            }
        }
        for (id, chord) in menubar::shared_keys(app, ctx).into_iter().flatten() {
            for shown in self.items.iter_mut().filter(|n| matches!(&n.action, Action::Command { id: i, .. } if *i == id)) {
                shown.rekey(chord.clone());
            }
        }
        for shown in &mut self.items {
            let on = menubar::for_focus(app, ctx, &shown.action).is_some_and(|action| menubar::enabled(app, &action));
            if on != shown.on {
                shown.item.set_enabled(on);
                shown.on = on;
            }
        }
    }
}

/// A native item, what it runs, and how it was last shown.
struct Native {
    item: MenuItem,
    action: Action,
    label: String,
    on: bool,
    chord: Option<Chord>,
    /// The menu it stands in.
    menu: Submenu,
}

impl Native {
    fn item(id: MenuId, label: &str, on: bool, chord: Option<&Chord>) -> MenuItem {
        MenuItem::with_id(id, escape(label), on, chord.and_then(accelerator))
    }

    /// Give the item another key, or none. It is made anew in its place, with the id it had: on
    /// macOS muda leaves the key of an item asked to have none.
    fn rekey(&mut self, chord: Option<Chord>) {
        if self.chord == chord {
            return;
        }
        let Some(at) = self.menu.items().iter().position(|i| i.id() == self.item.id()) else { return };
        let item = Native::item(self.item.id().clone(), &self.label, self.on, chord.as_ref());
        // (Out first: muda finds the item to take out by its id, which the new one has too.)
        if let Err(e) = self.menu.remove(&self.item).and_then(|()| self.menu.insert(&item, at)) {
            log::warn!("the menu bar's key for {} couldn't be changed: {e}", self.label);
        }
        self.item = item;
        self.chord = chord;
    }
}

/// The text on the clipboard, for Paste (none is an empty paste).
fn clipboard_text() -> String {
    arboard::Clipboard::new().and_then(|mut board| board.get_text()).unwrap_or_default()
}

/// A menu bar that was made, not yet the application's.
struct Built {
    menu: Menu,
    items: Vec<Native>,
    /// The system's Window and Help menus, told to AppKit once the bar is in place.
    window: Option<Submenu>,
    help: Option<Submenu>,
}

impl Built {
    /// Make it the application's menu bar, then name its Window and Help menus to AppKit. In that
    /// order: muda finds a submenu's native menu through the application's main menu, so one named
    /// before the bar is in place is silently not named at all, and without a Window menu AppKit
    /// lists no windows, in that menu or in the Dock's.
    fn put(&self) {
        self.menu.init_for_nsapp();
        if let Some(window) = &self.window {
            window.set_as_windows_menu_for_nsapp();
        }
        if let Some(help) = &self.help {
            help.set_as_help_menu_for_nsapp();
        }
        // Naming a menu fails without a word: say so, or the Dock quietly lists no windows.
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            let nsapp = objc2_app_kit::NSApplication::sharedApplication(mtm);
            if self.window.is_some() && nsapp.windowsMenu().is_none() {
                log::warn!("the menu bar's Window menu was not taken by the system: no windows are listed in it or in the Dock");
            }
            if self.help.is_some() && nsapp.helpMenu().is_none() {
                log::warn!("the menu bar's Help menu was not taken by the system");
            }
        }
    }
}

fn build(app: &MailApp) -> Result<Built, Box<dyn std::error::Error + Send + Sync>> {
    let words = menubar::app_text();
    let mut items: Vec<Native> = Vec::new();
    let menu = Menu::new();
    let (mut window_menu, mut help_menu) = (None, None);

    // MailCraft: About, Settings, the system's, and Quit (which asks first).
    let app_menu = Submenu::new("MailCraft", true);
    app_menu.append(&PredefinedMenuItem::about(Some(&words.about), None))?;
    app_menu.append(&PredefinedMenuItem::separator())?;
    for it in menubar::app_items() {
        app_menu.append(&native(app, &it, &app_menu, &mut items))?;
    }
    app_menu.append_items(&[
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::services(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(Some(&words.hide)),
        &PredefinedMenuItem::hide_others(None),
        &PredefinedMenuItem::show_all(None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(crate::quit::QUIT_MENU_ID, &words.quit, true, accelerator(&Chord { shift: false, alt: false, key: "Q".into() })),
    ])?;
    menu.append(&app_menu)?;

    let blocks = menubar::menus(app);
    let help = blocks.len().saturating_sub(1);
    for (n, block) in blocks.iter().enumerate() {
        // The system's Window menu stands before Help.
        if n == help {
            let window = Submenu::new(menubar::window_title(), true);
            window.append_items(&[&PredefinedMenuItem::minimize(Some(&words.minimize)), &PredefinedMenuItem::maximize(Some(&words.zoom))])?;
            menu.append(&window)?;
            window_menu = Some(window);
        }
        let sub = Submenu::new(escape(&block.title), true);
        for entry in &block.entries {
            match entry {
                Entry::Separator => sub.append(&PredefinedMenuItem::separator())?,
                Entry::Item(it) => sub.append(&native(app, it, &sub, &mut items))?,
            }
        }
        menu.append(&sub)?;
        if n == help {
            help_menu = Some(sub);
        }
    }
    Ok(Built { menu, items, window: window_menu, help: help_menu })
}

/// A native item for `it`, to go in `menu`, remembered in `items` under the id it carries.
fn native(app: &MailApp, it: &Item, menu: &Submenu, items: &mut Vec<Native>) -> MenuItem {
    let on = menubar::enabled(app, &it.action);
    let item = Native::item(MenuId::new(format!("{ID_PREFIX}{}", items.len())), &it.label, on, it.chord.as_ref());
    items.push(Native { item: item.clone(), action: it.action.clone(), label: it.label.clone(), on, chord: it.chord.clone(), menu: menu.clone() });
    item
}

/// muda reads `&` in a label as a mnemonic; a label's own is doubled.
fn escape(label: &str) -> String {
    label.replace('&', "&&")
}

/// ⌘ and the chord's key, as muda names them.
fn accelerator(c: &Chord) -> Option<Accelerator> {
    let mut chars = c.key.chars();
    let code = match (chars.next(), chars.next()) {
        (Some(','), None) => Code::Comma,
        (Some(ch), None) if ch.is_ascii_uppercase() => *LETTERS.get(usize::try_from(u32::from(ch) - u32::from('A')).ok()?)?,
        (Some(ch), None) if ch.is_ascii_digit() => *DIGITS.get(usize::try_from(u32::from(ch) - u32::from('0')).ok()?)?,
        _ if c.key == "Enter" => Code::Enter,
        _ => return None,
    };
    let mut modifiers = Modifiers::META;
    if c.shift {
        modifiers |= Modifiers::SHIFT;
    }
    if c.alt {
        modifiers |= Modifiers::ALT;
    }
    Some(Accelerator::new(modifiers, code))
}

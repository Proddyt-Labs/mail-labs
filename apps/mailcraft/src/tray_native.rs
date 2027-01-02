// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Windows notification area and macOS menu bar, created and owned on the GUI thread.

use std::sync::Arc;

#[cfg(target_os = "windows")]
use tray_icon::menu::MenuEvent;
use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[cfg(target_os = "windows")]
use super::{QUIT, SYNC};
use super::{SHOW, Signals};
use mailcraft_ui_egui::i18n::{self, Lang};

pub struct Backend {
    icon: Option<TrayIcon>,
    show: MenuItem,
    sync: MenuItem,
    quit: MenuItem,
    lang: Lang,
    icons: Option<[tray_icon::Icon; 2]>,
    badged: bool,
}

impl Backend {
    pub fn start(signals: Arc<Signals>) -> Self {
        let (show, sync, quit) = mailcraft_ui_egui::menubar::tray_text();
        let show = MenuItem::with_id("mailcraft.tray.show", show, true, None);
        let sync = MenuItem::with_id("mailcraft.tray.sync", sync, true, None);
        let quit = MenuItem::with_id("mailcraft.tray.quit", quit, true, None);
        let build = || -> Result<_, Box<dyn std::error::Error>> {
            #[cfg(target_os = "macos")]
            let [plain, badged] = super::template_icons();
            #[cfg(not(target_os = "macos"))]
            let [plain, badged] = super::icons().ok_or("MailCraft icon couldn't be read")?;
            let plain = to_icon(plain)?;
            let badged = to_icon(badged)?;
            let menu = Menu::new();
            menu.append_items(&[&show, &sync, &PredefinedMenuItem::separator(), &quit])?;
            let builder = TrayIconBuilder::new();
            #[cfg(target_os = "macos")]
            let builder = builder.with_icon_templated(plain.clone());
            #[cfg(not(target_os = "macos"))]
            let builder = builder.with_icon(plain.clone());
            let icon = builder.with_tooltip("MailCraft").with_menu(Box::new(menu)).with_menu_on_left_click(cfg!(target_os = "macos")).build()?;
            Ok((icon, [plain, badged]))
        };
        let (icon, icons) = match build() {
            Ok((icon, icons)) => (Some(icon), Some(icons)),
            Err(e) => {
                log::warn!("system tray unavailable; closing will exit MailCraft: {e}");
                (None, None)
            }
        };
        signals.online(icon.is_some());
        // muda has one global menu handler. The macOS app menu dispatches our ids too.
        #[cfg(target_os = "windows")]
        {
            let signals = signals.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                if let Some(action) = menu_action(event.id.as_ref()) {
                    signals.send(action);
                }
            })));
        }
        let clicks = signals;
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(event, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) {
                clicks.send(SHOW);
            }
        }));
        Self { icon, show, sync, quit, lang: i18n::current(), icons, badged: false }
    }

    pub fn poll(&mut self, badged: bool) {
        if self.badged != badged
            && let (Some(icon), Some([plain, unread])) = (&self.icon, &self.icons)
        {
            let next = Some(if badged { unread } else { plain }.clone());
            #[cfg(target_os = "macos")]
            let updated = icon.set_icon_templated(next);
            #[cfg(not(target_os = "macos"))]
            let updated = icon.set_icon(next);
            match updated {
                Ok(()) => self.badged = badged,
                Err(e) => log::debug!("tray icon couldn't be updated: {e}"),
            }
        }
        let lang = i18n::current();
        if self.lang != lang {
            self.lang = lang;
            let (show, sync, quit) = mailcraft_ui_egui::menubar::tray_text();
            self.show.set_text(show);
            self.sync.set_text(sync);
            self.quit.set_text(quit);
        }
    }
    pub fn ready(&self) -> bool {
        self.icon.is_some()
    }
}

/// macOS draws the icon at 2 pixels per point, so the 36 px artwork is 18 points high and stays
/// sharp on Retina displays; elsewhere the scale is not used.
fn to_icon(icon: egui::IconData) -> Result<tray_icon::Icon, tray_icon::BadIcon> {
    let scale = if cfg!(target_os = "macos") { 2.0 } else { 1.0 };
    tray_icon::Icon::from_rgba_with_scale(icon.rgba, icon.width, icon.height, scale)
}

#[cfg(target_os = "windows")]
fn menu_action(id: &str) -> Option<u8> {
    match id {
        "mailcraft.tray.show" => Some(SHOW),
        "mailcraft.tray.quit" => Some(QUIT),
        "mailcraft.tray.sync" => Some(SYNC),
        _ => None,
    }
}

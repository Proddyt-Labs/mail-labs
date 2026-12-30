// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A link from somebody else, as it is opened and as its address is copied: without its tracking
//! codes ([`mailcraft_link::without_tracking_codes`]) while the owner has that on. What is read,
//! quoted, sent and saved keeps the link as it was written. Every such place comes through here;
//! joining a meeting, unsubscribing, updates and MailCraft's own links don't, and [`Rules`] says
//! which links of a text that is shown are never touched: the owner's own and an invitation's.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui::{Key, Modifiers, OpenUrl, Popup, Response};
use mailcraft_html::{Block, BlockKind};
use mailcraft_link::{WebLink, without_tracking_codes};
use mailcraft_model::{Body, Message};

use crate::MailApp;
use crate::reading::Place;

/// The most of a message's `List-Unsubscribe` lines that are looked at.
const MAX_HEADERS: usize = 8;

/// What holds for the links of one thing that is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rules {
    /// The owner's "Remove tracking codes from links I open or copy".
    pub on: bool,
    /// Addresses never touched: the sender's unsubscribe addresses, a meeting's link to join by.
    pub keep: Vec<String>,
    /// None of them is touched: they are the owner's own text, or an invitation's, whose way into
    /// the meeting may be at a service the list doesn't know.
    pub untouched: bool,
}

impl Rules {
    pub fn new(on: bool) -> Rules {
        Rules { on, ..Rules::default() }
    }

    /// The rules for the links of `message`.
    pub fn of(on: bool, message: &Message) -> Rules {
        let untouched = message.attachments.iter().any(|a| a.is_calendar() || a.kept_meeting.is_some());
        let keep = message.header_values("List-Unsubscribe").take(MAX_HEADERS).flat_map(mailcraft_model::unsubscribe::addresses).collect();
        Rules { on, keep, untouched }
    }

    /// The rules for the links of `message` as it is shown at `place`.
    pub fn shown(app: &MailApp, place: Place, message: &Message) -> Rules {
        let on = app.ui.remove_tracking_codes;
        let own = Rules { on, untouched: true, ..Rules::default() };
        match place {
            // A signature of the owner's.
            Place::Preview => own,
            // The original under a reply is a copy without its calendar: what holds is what holds
            // for the original itself, and with the original gone there is no telling.
            Place::Quote => app.session.mailbox.message(message.id).map_or(own, |original| Rules::of(on, original)),
            Place::Pane | Place::Window(_) => Rules::of(on, message),
        }
    }

    /// The address `url` opens and copies as, when that isn't `url` itself.
    pub fn clean(&self, url: &str) -> Option<String> {
        if !self.on || self.untouched {
            return None;
        }
        let link = WebLink::parse(url.trim())?;
        if self.keep.iter().any(|kept| WebLink::parse(kept).as_ref() == Some(&link)) {
            return None;
        }
        without_tracking_codes(&link).map(WebLink::into_string)
    }

    /// What a link's tip says: where the address that will open leads, and that codes came off.
    pub fn tip(&self, url: &str) -> String {
        match self.clean(url) {
            Some(clean) => format!("{}\n{}", crate::reading::link_tip(&clean), removed()),
            None => crate::reading::link_tip(url),
        }
    }
}

pub(crate) fn removed() -> &'static str {
    tl!("Tracking codes removed")
}

/// A link of the text being written, when the original it answers or forwards holds it (Edit
/// original makes that text of the message): what it opens as. The owner's own links open as
/// they were written.
// lean: an address of the owner's that the original also holds counts as the original's.
pub(crate) fn from_original(app: &MailApp, url: &str) -> Option<String> {
    let original = app.session.mailbox.message(app.session.compose.as_ref()?.source?)?;
    // The cheap question first: most links have no codes to take off.
    let clean = Rules::of(app.ui.remove_tracking_codes, original).clean(url)?;
    let link = WebLink::parse(url.trim())?;
    targets(app, original).contains(link.as_str()).then_some(clean)
}

/// Where the links of `message` lead ([`link_targets`]). Its body is read as the quote reads it,
/// from disk when it was never shown or was let go of from memory. Kept for the message last asked
/// about, since a pointer on a link asks in every frame: read again only when the message or its
/// body changes. A body that can't be read has no links, and its links open as written.
fn targets(app: &MailApp, message: &Message) -> Arc<HashSet<String>> {
    let on_disk = message.kept.as_deref().map(|k| (k.text, k.html));
    let of = egui::Id::unique((message.id, message.body.html.as_deref(), message.body.text.as_str(), on_disk));
    let key = egui::Id::unique("mailcraft-original-links");
    if let Some((was, targets)) = app.ctx.as_ref().and_then(|ctx| ctx.data(|d| d.get_temp::<(egui::Id, Arc<HashSet<String>>)>(key)))
        && was == of
    {
        return targets;
    }
    let targets = Arc::new(app.session.loaded_message_where(message.id, |_| false).map(|whole| link_targets(&whole.body)).unwrap_or_default());
    if let Some(ctx) = &app.ctx {
        ctx.data_mut(|d| d.insert_temp(key, (of, Arc::clone(&targets))));
    }
    targets
}

/// Where the links of `body` lead, each whole and as it is read, not as its HTML spells it: those
/// the HTML makes, in every look, on text and on pictures, and the addresses that stand in it or in
/// the plain text. All of them: the HTML reader's limits are the only ones.
fn link_targets(body: &Body) -> HashSet<String> {
    let html = body.html.as_deref().unwrap_or("");
    let plain = body.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let plain = mailcraft_html::parse(&format!("<pre>{plain}</pre>"));
    let looks = mailcraft_html::media_envs(&mailcraft_html::media_lists(html)).0;
    // A link cut into many spans is one string, shared: taken once, however long it is.
    let mut found: HashMap<*const u8, Arc<str>> = HashMap::new();
    for mut blocks in looks.iter().map(|env| mailcraft_html::parse_in(html, env).blocks).chain([plain]) {
        mailcraft_html::link_addresses(&mut blocks);
        gather(&blocks, &mut found);
    }
    found.values().filter_map(|to| WebLink::parse(to)).map(WebLink::into_string).collect()
}

/// The links of `blocks`, inside tables too (which the reader nests only so deep).
fn gather(blocks: &[Block], found: &mut HashMap<*const u8, Arc<str>>) {
    let mut add = |to: &Arc<str>| {
        found.entry(to.as_ptr()).or_insert_with(|| Arc::clone(to));
    };
    for block in blocks {
        block.spans.iter().filter_map(|span| span.link.as_ref()).for_each(&mut add);
        if let BlockKind::Image { link: Some(to), .. } = &block.kind {
            add(to);
        }
    }
    for block in blocks {
        if let BlockKind::Table(table) = &block.kind {
            for cell in table.rows.iter().flat_map(|row| &row.cells) {
                gather(&cell.blocks, found);
            }
        }
    }
}

/// Open Original Link and Copy Original Link in the menu of a text that is being written, for a
/// link of it that opens without its codes. Whether one of them has the keyboard.
pub(crate) fn original_items(ui: &mut egui::Ui, url: &str) -> bool {
    let mut keyboard = false;
    for (label, opens) in [(tl_later!("Open Original Link"), true), (tl_later!("Copy Original Link"), false)] {
        let item = crate::text_menu::menu_item(ui, true, label, "");
        keyboard |= item.has_focus();
        if item.clicked() {
            if opens {
                ui.ctx().open_url(OpenUrl::new_tab(url.to_string()));
            } else {
                ui.ctx().copy_text(url.to_string());
            }
            ui.close();
        }
    }
    keyboard
}

/// The menu of a link drawn as a widget (an appointment's, a contact's), which there is only when
/// codes came off: the address that opens, and the original to open or copy. A right click opens
/// it, and so do Shift+F10 and the Menu key while the link has the keyboard; opened so, the link
/// has the keyboard again when it shuts.
pub(crate) fn menu(response: &Response, url: &str, rules: &Rules) {
    let Some(clean) = rules.clean(url) else { return };
    let ctx = &response.ctx;
    let by_key = response.has_focus() && ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10) || i.consume_key(Modifiers::NONE, Key::Menu));
    let at_link = response.id.with("menu-by-key");
    let id = Popup::default_response_id(response);
    if by_key {
        Popup::open_id(ctx, id);
        ctx.data_mut(|d| d.insert_temp(at_link, true));
    } else if response.secondary_clicked() {
        ctx.data_mut(|d| d.remove_temp::<bool>(at_link));
    }
    let mut popup = Popup::context_menu(response);
    // Opened by key there is no pointer to open at: under the link.
    if ctx.data(|d| d.get_temp::<bool>(at_link)).is_some() {
        popup = popup.anchor(response.rect);
    }
    popup.show(|ui| {
        let mut first = by_key;
        let mut item = |ui: &mut egui::Ui, label: &str| {
            let item = crate::text_menu::menu_item(ui, true, label, "");
            if std::mem::take(&mut first) {
                item.request_focus();
            }
            item.clicked()
        };
        if item(ui, tl_later!("Copy Link Address")) {
            ui.ctx().copy_text(clean.clone());
            ui.close();
        }
        if item(ui, tl_later!("Open Original Link")) {
            ui.ctx().open_url(OpenUrl::new_tab(url.to_string()));
            ui.close();
        }
        if item(ui, tl_later!("Copy Original Link")) {
            ui.ctx().copy_text(url.to_string());
            ui.close();
        }
    });
    // Shut by Escape or a choice; a click elsewhere takes the keyboard where it lands.
    if ctx.data(|d| d.get_temp::<bool>(at_link)).is_some() && !Popup::is_id_open(ctx, id) {
        ctx.data_mut(|d| d.remove_temp::<bool>(at_link));
        if !ctx.input(|i| i.pointer.any_click()) {
            response.request_focus();
        }
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages as a PDF to print or keep (#32): each under a header with its subject, sender,
//! recipients, date and attachments, its body as the reading pane shows it, in its light colours.
//! The text is drawn in the bundled faces, with the system's faces for other scripts behind them
//! ([`Session::print_fallbacks`]); pictures attached to the message or written into it are printed,
//! and nothing is fetched. A message whose body isn't on this computer yet is refused, not printed
//! from its preview; one with no server to fetch it from prints what is here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mailcraft_html::{BlockKind, Env};
use mailcraft_model::{Id, Message};
use mailcraft_print::{Doc, Face, Options, Paper};

use crate::cmd::fail;
use crate::{CmdError, Session};

/// The most messages one print takes.
pub const MAX_MESSAGES: usize = 100;
/// How wide a body is laid out for its `@media` rules, in CSS pixels: a printed page's.
const PAGE_PX: f32 = 650.0;
/// Most characters of a person's name in a printed message's header, as names are shown (#454):
/// as many as a sender's name from Microsoft keeps.
const PRINTED_NAME: usize = 256;
/// The most bytes of attached pictures one message prints, and a whole print.
pub const MAX_MESSAGE_PICTURE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PRINT_PICTURE_BYTES: usize = 256 * 1024 * 1024;
/// The most picture addresses of one message that are looked up.
pub(crate) const MAX_PICTURE_ADDRESSES: usize = 4_096;
/// What a message that isn't here yet is refused with.
pub const NOT_HERE: &str = "This message isn't on this computer yet. It will download when you're online.";

/// The words of a print, in the interface language: field, key in params, English.
macro_rules! labels {
    ($($field:ident $key:literal $english:literal,)*) => {
        /// The words of a printed header, page foot and table heads, in the interface language.
        #[derive(Clone, Debug)]
        pub struct Labels {
            $(pub $field: String,)*
        }

        impl Default for Labels {
            fn default() -> Labels {
                Labels { $($field: $english.into(),)* }
            }
        }

        impl Labels {
            /// The keys params name them by, with the English words.
            pub const KEYS: &[(&str, &str)] = &[$(($key, $english),)*];

            /// The labels params give (`{"from": …, "page": …}`), each at most 80 characters,
            /// the rest English.
            pub fn from_params(v: Option<&serde_json::Value>) -> Labels {
                let mut l = Labels::default();
                let Some(v) = v else { return l };
                let take = |key: &str, slot: &mut String| {
                    if let Some(text) = v.get(key).and_then(|t| t.as_str()).map(str::trim).filter(|t| !t.is_empty()) {
                        *slot = text.chars().filter(|c| !c.is_control()).take(80).collect();
                    }
                };
                $(take($key, &mut l.$field);)*
                l
            }

            /// The labels as params.
            pub fn to_params(&self) -> serde_json::Value {
                let mut map = serde_json::Map::new();
                $(map.insert($key.into(), serde_json::Value::String(self.$field.clone()));)*
                serde_json::Value::Object(map)
            }
        }
    };
}

labels! {
    from "from" "From:",
    sent "sent" "Sent:",
    to "to" "To:",
    cc "cc" "Cc:",
    attachments "attachments" "Attachments:",
    page "page" "Page {n} of {m}",
    calendar "calendar" "Calendar",
    contacts "contacts" "Contacts",
    tasks "tasks" "Tasks",
    all_day "allDay" "All day",
    nothing "nothing" "Nothing planned",
    subject "subject" "Subject",
    due "due" "Due",
    status "status" "Status",
    importance "importance" "Importance",
    categories "categories" "Categories",
    completed "completed" "Completed",
    not_completed "notCompleted" "Not completed",
    high "high" "High",
    normal "normal" "Normal",
    low "low" "Low",
    email "email" "Email",
    phone "phone" "Phone",
    address "address" "Address",
    birthday "birthday" "Birthday",
    notes "notes" "Notes",
    no_category "noCategory" "No category",
    web_pictures "webPictures" "Pictures from the web weren't printed.",
}

/// What a print takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum What {
    /// Messages: those named, else the selected.
    #[default]
    Messages,
    /// The calendar's days `from`–`to` (default the days in view) in a style (default a month
    /// grid when a month is in view, else each day in turn).
    Calendar { from: Option<mailcraft_time::Date>, to: Option<mailcraft_time::Date>, style: Option<crate::print_views::CalendarStyle> },
    /// Contacts: those named, else those the People list shows.
    Contacts,
    /// Tasks: those named, else those the Tasks list shows.
    Tasks,
}

impl What {
    /// What the module in view prints.
    pub fn of_view(s: &Session) -> What {
        match s.view.module {
            crate::Module::Mail => What::Messages,
            crate::Module::Calendar => What::Calendar { from: None, to: None, style: None },
            crate::Module::People => What::Contacts,
            crate::Module::Tasks => What::Tasks,
        }
    }
}

/// What to print and how.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub what: What,
    /// The messages, contacts or tasks, in their order; empty for the selected messages, or what
    /// the list shows.
    pub ids: Vec<Id>,
    pub labels: Labels,
    /// `None`: the paper of the owner's region.
    pub paper: Option<Paper>,
    /// Pictures from the web the window already has, by their address: they print in the
    /// messages of `pictures_shown`, those whose pictures the owner has let show. Nothing is
    /// fetched to print (`docs/mail-privacy-rules.md`).
    pub web_pictures: HashMap<String, Arc<Vec<u8>>>,
    pub pictures_shown: Vec<Id>,
}

impl Session {
    /// The messages `ids` names, or the selected ones, at most [`MAX_MESSAGES`]: what a print
    /// takes, as it takes them.
    pub fn print_targets(&self, ids: &[Id]) -> Result<Vec<Id>, CmdError> {
        let ids: Vec<Id> = if ids.is_empty() {
            // Less a collapsed group's row, which stands for no message (#929).
            self.selected_alone_now()
        } else {
            ids.to_vec()
        };
        if ids.is_empty() {
            return Err(fail("select a message first"));
        }
        if ids.len() > MAX_MESSAGES {
            return Err(fail(format!("print at most {MAX_MESSAGES} messages at a time")));
        }
        for id in &ids {
            if self.mailbox.message(*id).is_none() {
                return Err(failed!("no message with id {id}", id = *id));
            }
        }
        Ok(ids)
    }

    /// [`Session::print_targets`], each of them here whole: one whose body isn't downloaded yet
    /// from its server is refused (its preview is all that is here, and printing that would leave
    /// the rest out unsaid). One with no server record has nothing to fetch, and prints what is
    /// here.
    ///
    /// An Encrypted message is refused, opened or not (#2423): what is stored is only its
    /// envelope, and what it opens to is held in memory only (`crate::decrypt`), never written
    /// out, which a print or a PDF would do.
    pub fn print_ids(&self, ids: &[Id]) -> Result<Vec<Id>, CmdError> {
        let ids = self.print_targets(ids)?;
        if let Some(m) = ids.iter().filter_map(|id| self.mailbox.message(*id)).find(|m| m.never_coming()) {
            return Err(fail(crate::cmd::ews_mail::too_large_said(self, m)));
        }
        if ids.iter().filter_map(|id| self.mailbox.message(*id)).any(|m| m.unfetched && m.server.is_some()) {
            return Err(fail(NOT_HERE));
        }
        if let Some(m) = ids.iter().filter_map(|id| self.mailbox.message(*id)).find(|m| self.stored_encrypted(m)) {
            let subject = m.subject.clone();
            return Err(failed!("“{subject}” is Encrypted: what it says is held in memory only, so it isn't printed or saved as a PDF", subject));
        }
        Ok(ids)
    }

    /// The paper of the owner's region.
    pub fn print_paper(&self) -> Paper {
        self.date_region.as_deref().map_or(Paper::A4, Paper::for_region)
    }

    /// What `request` asks for as documents to print.
    pub fn print_docs(&self, request: &Request) -> Result<Vec<Doc>, CmdError> {
        self.print_prepare(request)?.pictures().map_err(CmdError::Failed)
    }

    /// The calendar, contacts or tasks `request` names, as documents.
    fn print_views(&self, request: &Request) -> Result<Vec<Doc>, CmdError> {
        match request.what {
            What::Messages => Ok(Vec::new()),
            What::Calendar { from, to, style } => {
                // A month in view prints that month: its grid's days of the months either side are
                // shaded in it, not printed as months of their own. Chosen weeks print those weeks
                // (#2431), each month they touch with its days outside them shaded.
                let (view_from, view_to) = if self.view.calendar == crate::CalView::Month && self.view.selected_weeks().is_none() {
                    (self.view.date.start_of_month(), self.view.date.end_of_month())
                } else {
                    crate::cmd::view::calendar_range(self)
                };
                let from = from.unwrap_or(view_from);
                let to = to.unwrap_or(view_to);
                let style = style.unwrap_or(if self.view.calendar == crate::CalView::Month {
                    crate::print_views::CalendarStyle::Month
                } else {
                    crate::print_views::CalendarStyle::Agenda
                });
                Ok(vec![self.print_calendar(from, to, style, &request.labels)?])
            }
            What::Contacts => Ok(vec![self.print_contacts(&request.ids, &request.labels)?]),
            What::Tasks => Ok(vec![self.print_tasks(&request.ids, &request.labels)?]),
        }
    }

    /// What `request` prints, with what is slow to have (the pictures kept on disk, the fonts)
    /// left for [`Prepared::finish`], which needs no session: the window runs it on a thread of
    /// its own. The messages are named and checked here, and their bodies read; the calendar,
    /// contacts and tasks are built whole.
    pub fn print_prepare(&self, request: &Request) -> Result<Prepared, CmdError> {
        if request.what != What::Messages {
            let docs = self.print_views(request)?;
            return Ok(Prepared { docs, wanted: Vec::new(), left_out: Vec::new(), note: String::new(), groups: self.print_font_groups() });
        }
        let mut docs = Vec::new();
        let mut wanted = Vec::new();
        let mut left_out = Vec::new();
        for id in self.print_ids(&request.ids)? {
            // The body alone: each picture it shows is read by itself, once it is known to fit.
            let m = self.loaded_message_where(id, |_| false)?;
            let web = request.pictures_shown.contains(&id).then_some(&request.web_pictures);
            let (doc, pictures, web_left_out) = print_doc(self, &m, &request.labels, web);
            wanted.extend(pictures.into_iter().map(|p| (docs.len(), p)));
            left_out.push(web_left_out);
            docs.push(doc);
        }
        let note = request.labels.web_pictures.clone();
        Ok(Prepared { docs, wanted, left_out, note, groups: self.print_font_groups() })
    }
}

impl Session {
    fn print_header(&self, m: &Message, labels: &Labels) -> Vec<(String, String)> {
        let mut fields = Vec::new();
        // (People as names are shown, #454.)
        let from = m.from.shown_full(PRINTED_NAME);
        if !from.trim().is_empty() {
            fields.push((labels.from.clone(), from));
        }
        if m.date != 0 {
            let local = self.local(m.date);
            let d = local.date;
            let day = mailcraft_i18n::date::Day { year: d.year, month: d.month, day: d.day, weekday: d.weekday().index() };
            fields.push((labels.sent.clone(), format!("{} {}", mailcraft_i18n::date::long(&self.dated(), day), self.time_said(local))));
        }
        // (A line only when somebody on it shows something.)
        for (label, list) in [(&labels.to, &m.to), (&labels.cc, &m.cc)] {
            let (line, more) = mailcraft_model::shown_list_capped(list, 200, PRINTED_NAME);
            match (line.is_empty(), more) {
                (true, 0) => {}
                (true, more) => fields.push((label.clone(), format!("+{more}"))),
                (false, 0) => fields.push((label.clone(), line)),
                (false, more) => fields.push((label.clone(), format!("{line}; +{more}"))),
            }
        }
        let files: Vec<&str> = m.listed_attachments().map(|(_, a)| a.name.as_str()).take(200).collect();
        if !files.is_empty() {
            fields.push((labels.attachments.clone(), files.join("; ")));
        }
        fields
    }

    /// The faces to print in: the bundled ones, and the system's for other scripts
    /// ([`Session::print_fallbacks`], else [`crate::system_fonts::fallback_paths`]). They are
    /// read and checked once and kept for the next print, while the files are the same.
    pub fn print_fonts(&self) -> Result<mailcraft_print::Fonts, CmdError> {
        fonts_for(self.print_font_groups())
    }

    /// The fallback faces' files a print looks at: a group for each script, its files best first
    /// (the host's are one file each).
    fn print_font_groups(&self) -> Vec<Vec<std::path::PathBuf>> {
        match &self.print_fallbacks {
            Some(paths) => paths.iter().map(|p| vec![p.clone()]).collect(),
            None => crate::system_fonts::fallback_paths(),
        }
    }

    /// The options a print of `docs` is laid out with.
    pub fn print_options(&self, docs: &[Doc], request: &Request) -> Options {
        let title = docs.first().map(|d| d.title.clone()).unwrap_or_default();
        Options { paper: request.paper.unwrap_or_else(|| self.print_paper()), title, page_label: request.labels.page.clone() }
    }

    /// The messages of `request` as a PDF, with how many pages and messages it has, and whether
    /// it stops at the most pages a print has, with something left out.
    pub fn print_pdf(&self, request: &Request) -> Result<(Vec<u8>, usize, usize, bool), CmdError> {
        let docs = self.print_docs(request)?;
        let fonts = self.print_fonts()?;
        let options = self.print_options(&docs, request);
        let (bytes, pages, cut) = render(&docs, &fonts, &options).map_err(fail)?;
        Ok((bytes, pages, docs.len(), cut))
    }
}

/// The bundled faces with those of `groups` behind them, read and checked once and kept while the
/// files are the same.
fn fonts_for(groups: Vec<Vec<std::path::PathBuf>>) -> Result<mailcraft_print::Fonts, CmdError> {
    // lean: the last fonts stay until quit (the system's fallback faces can be tens of MB); drop
    // them when the Print dialog closes if that ever matters.
    static KEPT: Mutex<Option<(Vec<Vec<std::path::PathBuf>>, mailcraft_print::Fonts)>> = Mutex::new(None);
    if let Ok(kept) = KEPT.lock()
        && let Some((known, fonts)) = kept.as_ref()
        && *known == groups
    {
        return Ok(fonts.clone());
    }
    let fallbacks = fallback_faces(&groups);
    let fonts = mailcraft_print::bundled(fallbacks).ok_or_else(|| fail("the font to print in can't be read"))?;
    if let Ok(mut kept) = KEPT.lock() {
        *kept = Some((groups, fonts.clone()));
    }
    Ok(fonts)
}

/// The faces of `groups` (a group for each script, its files best first): the first file of each
/// that is a face this prints with, a file an earlier group took covering its group too, at most
/// as many as a print takes beside the bundled faces.
pub(crate) fn fallback_faces(groups: &[Vec<std::path::PathBuf>]) -> Vec<Face> {
    let mut faces: Vec<Face> = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut taken: Vec<&std::path::PathBuf> = Vec::new();
        for group in groups {
            if faces.len() >= mailcraft_print::MAX_FACES.saturating_sub(4) {
                break;
            }
            if group.iter().any(|p| taken.contains(&p)) {
                continue;
            }
            for path in group {
                let fits = std::fs::metadata(path).is_ok_and(|m| m.len() <= mailcraft_print::MAX_FACE_BYTES as u64);
                if let Some(face) = fits.then(|| std::fs::read(path).ok()).flatten().and_then(|bytes| Face::new(bytes, 0)) {
                    faces.push(face);
                    taken.push(path);
                    break;
                }
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = groups;
    faces
}

/// Message `id` of a print wasn't sent whole by its server (`gone`: it isn't there any more).
pub fn not_sent(s: &Session, id: Id, gone: bool) -> CmdError {
    let subject = s.mailbox.message(id).map(|m| m.subject.clone()).unwrap_or_default();
    if gone {
        failed!("“{subject}” wasn't found on its server, so it can't be printed", subject)
    } else {
        failed!("the server wouldn't send “{subject}” whole, so it can't be printed", subject)
    }
}

/// Message `id` of a print came from its server whole but wasn't kept here.
pub fn not_kept(s: &Session, id: Id) -> CmdError {
    let subject = s.mailbox.message(id).map(|m| m.subject.clone()).unwrap_or_default();
    failed!("“{subject}” came from its server but couldn't be kept on this computer, so it can't be printed", subject)
}

/// The messages a print of `id` with `params` takes, as it takes them, when it prints messages.
pub fn printed(s: &Session, id: &str, params: &serde_json::Value) -> Option<Vec<Id>> {
    if !matches!(id, "file.print" | "file.saveAsPdf") {
        return None;
    }
    let request = crate::cmd::file::print_request(s, params).ok()?;
    if request.what != What::Messages {
        return None;
    }
    s.print_targets(&request.ids).ok()
}

/// Whether command `id` prints.
pub fn prints(id: &str) -> bool {
    matches!(id, "file.print" | "file.saveAsPdf")
}

/// `docs` laid out once as a PDF, with its page count and whether it stops at the most pages with
/// something left out; what is said when that can't be done.
/// Needs no [`Session`]: the window runs it on a thread of its own.
pub fn render(docs: &[Doc], fonts: &mailcraft_print::Fonts, options: &Options) -> Result<(Vec<u8>, usize, bool), String> {
    mailcraft_print::pdf(docs, fonts, options).map_err(|e| e.to_string())
}

/// Message `m` as a document to print. Each attachment a picture of its body names is taken
/// once, by its place, however the body spells its address; and only when it is a picture the
/// reading pane shows, within the caps for one picture, one message and the print (`room`). A
/// picture on the web prints when the window has it (`web`, for a message whose pictures the
/// owner let show); the addresses of the others are given back, to be left out with one line
/// saying so, not each one's alt text ([`Prepared::pictures`]).
fn print_doc(
    s: &Session,
    m: &Message,
    labels: &Labels,
    web: Option<&HashMap<String, Arc<Vec<u8>>>>,
) -> (Doc, Vec<Wanted>, std::collections::HashSet<String>) {
    let fields = s.print_header(m, labels);
    let blocks = body_blocks(m);
    let mut left_out = std::collections::HashSet::new();
    let mut wanted: Vec<Wanted> = Vec::new();
    let mut by_place: HashMap<usize, Option<usize>> = HashMap::new();
    let mut named = std::collections::HashSet::new();
    for picture in mailcraft_html::images(&blocks).into_iter().take(MAX_PICTURE_ADDRESSES) {
        let BlockKind::Image { src, data: None, .. } = &picture.kind else { continue };
        let src = src.trim();
        if !named.insert(src.to_string()) {
            continue;
        }
        let Some(index) = mailcraft_model::shown::part_for(&m.attachments, src).map(|(i, _)| i) else {
            if !mailcraft_html::is_embedded(src) {
                match web.and_then(|w| w.get(src)).filter(|d| d.len() <= mailcraft_print::MAX_PICTURE_BYTES) {
                    Some(data) => {
                        let data = data.clone();
                        wanted.push(Wanted { srcs: vec![src.to_string()], size: data.len(), web: true, read: Box::new(move || Some(data.clone())) });
                    }
                    None => drop(left_out.insert(src.to_string())),
                }
            }
            continue;
        };
        let slot = by_place.entry(index).or_insert_with(|| {
            // Judged by its size and kind before a byte of it is read.
            let a = m.attachments.get(index)?;
            let size = a.size();
            if size > mailcraft_print::MAX_PICTURE_BYTES || !mailcraft_model::shown::is_picture_part(a) {
                return None;
            }
            let read = s.attachment_reader(a).ok()?;
            wanted.push(Wanted { srcs: Vec::new(), size, web: false, read: Box::new(move || read().ok()) });
            Some(wanted.len() - 1)
        });
        if let Some(w) = slot.and_then(|i| wanted.get_mut(i)) {
            w.srcs.push(src.to_string());
        }
    }
    // Past the most addresses looked up, a picture on the web is left out unlooked-at too.
    for picture in mailcraft_html::images(&blocks).into_iter().skip(MAX_PICTURE_ADDRESSES) {
        if let BlockKind::Image { src, data: None, .. } = &picture.kind
            && !named.contains(src.trim())
            && !mailcraft_html::is_embedded(src)
        {
            left_out.insert(src.trim().to_string());
        }
    }
    (Doc { title: m.subject.clone(), fields, blocks, pictures: HashMap::new() }, wanted, left_out)
}

/// `doc` without the pictures from the web at the addresses `gone`, and with one line at its top
/// saying `note` instead.
fn leave_out(doc: &mut Doc, gone: &std::collections::HashSet<String>, note: &str) {
    if gone.is_empty() {
        return;
    }
    without_pictures(&mut doc.blocks, gone);
    let note = mailcraft_html::Span { color: Some(mailcraft_html::Rgb(0x60, 0x60, 0x60)), ..mailcraft_html::Span::plain(note) };
    doc.blocks.insert(0, mailcraft_html::Block::new(BlockKind::Paragraph, vec![note]));
}

/// `blocks` without the pictures at the addresses `gone`, inside tables too.
pub(crate) fn without_pictures(blocks: &mut Vec<mailcraft_html::Block>, gone: &std::collections::HashSet<String>) {
    blocks.retain(|b| !matches!(&b.kind, BlockKind::Image { src, .. } if gone.contains(src.trim())));
    // What is first in its container isn't beside anything (the html crate's rule).
    if let Some(first) = blocks.first_mut() {
        first.beside = false;
    }
    for b in blocks {
        if let BlockKind::Table(table) = &mut b.kind {
            for cell in table.rows.iter_mut().flat_map(|r| r.cells.iter_mut()) {
                without_pictures(&mut cell.blocks, gone);
            }
        }
    }
}

/// A picture of a message to read for a print: the addresses its body names it by, its size, and
/// how its bytes are had (from memory, or from where they are kept).
struct Wanted {
    srcs: Vec<String>,
    size: usize,
    /// A picture from the web: left out with the others when it doesn't fit.
    web: bool,
    read: Box<dyn Fn() -> Option<Arc<Vec<u8>>> + Send + Sync>,
}

/// A print made ready on the window's thread ([`Session::print_prepare`]): its documents, the
/// pictures still to read into them, and the fonts to read.
pub struct Prepared {
    docs: Vec<Doc>,
    wanted: Vec<(usize, Wanted)>,
    /// For each document, the pictures from the web it leaves out, and the line that says so.
    left_out: Vec<std::collections::HashSet<String>>,
    note: String,
    groups: Vec<Vec<std::path::PathBuf>>,
}

impl Prepared {
    /// The documents, as far as they are known before their pictures are read (titles, for the
    /// file's name and properties).
    pub fn docs(&self) -> &[Doc] {
        &self.docs
    }

    /// The documents with their pictures read: each picture once, in the order the messages show
    /// them, within the caps for a message and for the print; one that can't be read, or isn't a
    /// picture by its bytes after all, is left out.
    pub fn pictures(self) -> Result<Vec<Doc>, String> {
        let Prepared { mut docs, wanted, mut left_out, note, .. } = self;
        let mut room = MAX_PRINT_PICTURE_BYTES;
        let mut taken: HashMap<usize, usize> = HashMap::new();
        for (doc, w) in wanted {
            let used = taken.entry(doc).or_insert(0);
            let data = if used.saturating_add(w.size) > MAX_MESSAGE_PICTURE_BYTES || w.size > room { None } else { (w.read)() };
            let Some(data) = data.filter(|d| d.len() <= w.size.max(mailcraft_print::MAX_PICTURE_BYTES) && mailcraft_model::shown::is_picture(d))
            else {
                // A picture from the web past the caps is left out with the others, as one line.
                if w.web
                    && let Some(gone) = left_out.get_mut(doc)
                {
                    gone.extend(w.srcs);
                }
                continue;
            };
            *used += data.len();
            room = room.saturating_sub(data.len());
            if let Some(d) = docs.get_mut(doc) {
                for src in w.srcs {
                    d.pictures.insert(src, data.clone());
                }
            }
        }
        for (doc, gone) in docs.iter_mut().zip(&left_out) {
            leave_out(doc, gone, &note);
        }
        Ok(docs)
    }

    /// The documents with their pictures, and the fonts to print them in: what is slow, done off
    /// the window's thread.
    pub fn finish(self) -> Result<(Vec<Doc>, mailcraft_print::Fonts), String> {
        let groups = self.groups.clone();
        let docs = self.pictures()?;
        let fonts = fonts_for(groups).map_err(|e| e.to_string())?;
        Ok((docs, fonts))
    }
}

/// A message's display blocks as the reading pane takes them: from its HTML when that shows
/// something, else from its text.
fn body_blocks(m: &Message) -> Vec<mailcraft_html::Block> {
    let env = Env::for_pane(PAGE_PX, false);
    if let Some(html) = m.body.html.as_deref() {
        let read = mailcraft_html::parse_in(html, &env);
        // The body the reading pane shows, by the one rule everyone who reads a message goes by.
        let names_a_part = |src: &str| mailcraft_model::shown::part_for(&m.attachments, src).is_some();
        if mailcraft_html::shows_html(&read.blocks, &m.body.text, mailcraft_model::shown::CAN_DOWNLOAD, names_a_part) {
            return read.blocks;
        }
    }
    mailcraft_html::text_blocks(&m.body.text)
}

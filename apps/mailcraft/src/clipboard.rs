// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system's clipboard with HTML on it, for the body of a message being written
//! ([`mailcraft_ui_egui::Services::clipboard`]): a copy puts the selection there as HTML of the
//! set and as text, and a paste takes HTML when the clipboard has some (the engine reduces it to
//! the set: nothing in it runs or is fetched; the one exception is a GIF picked in Windows' emoji
//! panel, which the clipboard names by its web address and a paste downloads, `download_picture`).
//! egui's own clipboard carries text only. Paste in a
//! text's menu, for which no key press has the system hand over its text, reads the text here.
//!
//! Through `arboard`, which egui's window layer already uses: the Windows clipboard ("HTML
//! Format"), the macOS pasteboard (`public.html`), and on Linux and FreeBSD the Wayland
//! compositor's data-control protocol where it has one (KDE Plasma, wlroots compositors), else
//! the X11 clipboard (an X11 session, or XWayland, which hands it on to Wayland programs).
//!
//! Under Wayland in the Flatpak neither of those is there (no data-control protocol, no X11), so
//! HTML, pictures and text are read through winit's own `wl_data_device`, the one the window
//! already uses for its text and file drops: the types asked for and the caps are in
//! `clipboard_mime`. Text is written through that same device first where the compositor has no
//! data-control protocol (GNOME): `arboard` would put it on XWayland's clipboard and call that
//! done, though not every Wayland program gets it from there (#2838). Elsewhere it is written
//! so when `arboard` cannot open a clipboard. That device's writer takes text alone, so an
//! in-process HTML copy is retained for a matching text paste (#1217), for as long as the
//! clipboard is this window's: HTML or text another program offers there invalidates it.
//!
//! One clipboard is opened at the first copy or paste and kept: on X11 and Wayland what was
//! copied is served from this program for as long as it holds the clipboard.

use std::cell::RefCell;

use mailcraft_mime_model::rich::COPIED_CELL_MARK;
use mailcraft_ui_egui::{RichClipboard, clipboard_picture_png as png};

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use winit::platform::wayland::Clipboard as WaylandBoard;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::clipboard_mime::{HTML_MIMES, IMAGE_MIMES, MAX_HTML_BYTES, MAX_PICTURE_BYTES, TEXT_MIMES, decode_html, png_fits};

/// The most HTML one paste takes, in bytes (the engine's own limit).
const MAX_HTML: usize = 4 << 20;

/// How long the download of the GIF a clipboard names by its web address goes on, on a thread of
/// its own while the window runs: a picture of a few megabytes takes a moment, a server that
/// doesn't answer is let go of (the still frame stays).
const PASTE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);

/// The system's clipboard. `display` is the window's `wl_display` when it runs under Wayland.
pub fn board(display: Option<std::ptr::NonNull<std::ffi::c_void>>) -> Option<Box<dyn RichClipboard>> {
    #[cfg_attr(not(any(target_os = "linux", target_os = "freebsd")), allow(unused_mut))]
    let mut board = Board::default();
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        board.wayland = display.and_then(WaylandBoard::for_display);
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    let _ = display;
    Some(Box::new(board))
}

/// The window's `wl_display`, when it runs under Wayland.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub fn wayland_display(window: &impl winit::raw_window_handle::HasDisplayHandle) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
    match window.display_handle().ok()?.as_raw() {
        winit::raw_window_handle::RawDisplayHandle::Wayland(handle) => Some(handle.display),
        _ => None,
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd", test))]
#[derive(Default)]
struct FallbackHtml(RefCell<Option<(String, String)>>);

#[cfg(any(target_os = "linux", target_os = "freebsd", test))]
impl FallbackHtml {
    fn remember(&self, text: &str, html: &str) {
        *self.0.borrow_mut() = Some((text.to_string(), html.to_string()));
    }

    /// The HTML copied with `text`, unless another program has copied since (`another`), the same
    /// words too.
    fn matching(&self, text: &str, another: bool) -> Option<String> {
        if another {
            self.clear();
        }
        let cached = self.0.borrow().clone();
        match cached {
            Some((cached_text, html)) if cached_text == text => Some(html),
            Some(_) => {
                self.clear();
                None
            }
            None => None,
        }
    }

    fn clear(&self) {
        *self.0.borrow_mut() = None;
    }
}

#[derive(Default)]
struct Board {
    open: RefCell<Option<arboard::Clipboard>>,
    /// Winit's clipboard on the compositor's `wl_data_device`, under Wayland.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    wayland: Option<WaylandBoard>,
    /// HTML accompanying text written through winit, whose Wayland API only writes text.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fallback_html: FallbackHtml,
    /// Whether the compositor has a data-control protocol, asked at each copy until it has said.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    data_control: std::cell::Cell<Option<bool>>,
}

impl Board {
    fn with<R>(&self, f: impl FnOnce(&mut arboard::Clipboard) -> Result<R, arboard::Error>) -> Result<R, String> {
        let mut open = self.open.try_borrow_mut().map_err(|_| "the clipboard is busy".to_string())?;
        if open.is_none() {
            *open = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
        }
        match open.as_mut() {
            Some(board) => f(board).map_err(|e| e.to_string()),
            None => Err("no clipboard".into()),
        }
    }

    /// Writes with `primary` (`arboard`) or through the window's Wayland device, and says whether
    /// it was the device, which took the text alone.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn write(&self, text: &str, primary: impl FnOnce() -> Result<(), String>) -> (Result<(), String>, bool) {
        let Some(wayland) = &self.wayland else { return (primary(), false) };
        if self.data_control.get().is_none() {
            self.data_control.set(has_data_control());
        }
        wayland_write(self.data_control.get() == Some(false), text, |text| wayland.store_text(text.to_owned()).map_err(|e| e.to_string()), primary)
    }
}

impl RichClipboard for Board {
    fn put(&self, html: &str, text: &str) -> Result<(), String> {
        let primary = || self.with(|b| b.set().html(html, Some(text)));
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let (r, fallback_used) = self.write(text, primary);
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let r = primary();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if r.is_ok() && self.wayland.is_some() {
            if fallback_used {
                self.fallback_html.remember(text, html);
            } else {
                self.fallback_html.clear();
            }
        }
        if let Err(e) = &r {
            log::warn!("the clipboard took no HTML or text: {e}");
        }
        r
    }

    fn put_text(&self, text: &str) -> Result<(), String> {
        let primary = || self.with(|b| b.set_text(text.to_owned()));
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let (r, _) = self.write(text, primary);
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let r = primary();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if r.is_ok() {
            self.fallback_html.clear();
        }
        if let Err(e) = &r {
            log::warn!("the clipboard took no text: {e}");
        }
        r
    }

    fn put_image(&self, bytes: &[u8]) -> Result<(), String> {
        // Decoded only by the reading pane's guarded decoder: what is on a message is hostile.
        let (width, height, pixels) = mailcraft_ui_egui::picture_rgba(bytes).ok_or("the picture can't be copied")?;
        let data = arboard::ImageData { width, height, bytes: std::borrow::Cow::Owned(pixels) };
        let r = self.with(|b| b.set_image(data));
        // HTML kept beside an earlier text no longer belongs to what the clipboard holds.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if r.is_ok() {
            self.fallback_html.clear();
        }
        if let Err(e) = &r {
            log::warn!("the clipboard took no picture: {e}");
        }
        r
    }

    fn html(&self) -> Option<String> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(wayland) = &self.wayland {
            match wayland.load_mime(&HTML_MIMES, MAX_HTML_BYTES) {
                Ok((_, bytes)) => {
                    self.fallback_html.clear();
                    return html_of(&decode_html(&bytes));
                }
                // Nothing of that kind offered: `arboard` may still have some.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // The owner didn't answer in time: asking it again through `arboard` would wait as long.
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return None,
                Err(e) => log::debug!("the Wayland clipboard gave no HTML: {e}"),
            }
            match wayland.load_text() {
                Ok(text) => {
                    // (Never so for this window's own selection: the device knows it by a mark.)
                    let another = wayland.offers(&TEXT_MIMES);
                    if let Some(html) = self.fallback_html.matching(&text, another) {
                        return html_of(&html);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return None,
                Err(_) => {}
            }
        }
        let html = self.with(|b| b.get().html()).ok()?;
        html_of(&html)
    }

    fn text(&self) -> Option<String> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(wayland) = &self.wayland {
            match wayland.load_text() {
                Ok(text) => return Some(text),
                // The owner didn't answer in time: asking it again through `arboard` would wait as long.
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return None,
                Err(_) => {}
            }
        }
        // All of it, as Ctrl+V has it: what is too much for a message is refused where the paste
        // is made (`edit.paste`), the same for both.
        self.with(|b| b.get_text()).ok()
    }

    fn image(&self) -> Option<Vec<u8>> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(wayland) = &self.wayland {
            match wayland.load_mime(&IMAGE_MIMES, MAX_PICTURE_BYTES) {
                Ok((_, bytes)) => return png_fits(&bytes).then_some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // The owner didn't answer in time: asking it again through `arboard` would wait as long.
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return None,
                Err(e) => log::debug!("the Wayland clipboard gave no picture: {e}"),
            }
        }
        let image = self.with(|b| b.get_image()).ok()?;
        png(image.width, image.height, &image.bytes)
    }

    /// Windows only: its emoji panel is the one place a GIF comes on the clipboard as its web
    /// address beside a still frame (`mailcraft_ui_egui` `web_gif`). Elsewhere nothing is downloaded.
    fn picture_downloader(&self) -> Option<mailcraft_ui_egui::PictureDownloader> {
        cfg!(windows).then(|| std::sync::Arc::new(download_gif) as mailcraft_ui_egui::PictureDownloader)
    }

    fn has_image(&self) -> bool {
        // Winit says from the types on offer, without a read; when it can't, read as before.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(wayland) = &self.wayland
            && wayland.offers(&IMAGE_MIMES)
        {
            return true;
        }
        self.image().is_some()
    }
}

/// The GIF at `url`, which the person picked in the emoji panel and pasted: on a thread of its own,
/// given [`PASTE_PATIENCE`] and no more, and let go of when that goes by.
fn download_gif(url: &str) -> Option<Vec<u8>> {
    use mailcraft_net::pictures::{Cancel, fetch_secure_cancellable};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let cancel = Cancel::new();
    let (finished, finish) = channel::<()>();
    let timer = std::thread::Builder::new()
        .spawn({
            let cancel = cancel.clone();
            move || {
                if finish.recv_timeout(PASTE_PATIENCE) == Err(RecvTimeoutError::Timeout) {
                    cancel.cancel();
                }
            }
        })
        // No timer, no download: a fetch nothing could stop would hold on for the default 30 s.
        .map_err(|e| log::debug!("the GIF on the clipboard was not downloaded: no timer to stop it: {e}"))
        .ok()?;
    // Secure addresses alone, a redirect to `http://` included: what is asked for is never sent in the clear.
    let got = fetch_secure_cancellable(url, &cancel);
    // Dropping the sender wakes the timer, which then has nothing to cancel.
    drop(finished);
    let _ = timer.join();
    got.map_err(|e| log::debug!("the GIF on the clipboard was not downloaded: {e}")).ok()
}

/// Whether the compositor has the data-control protocol `arboard` needs to be a Wayland clipboard.
/// When it can't be told (`None`), `arboard` goes first, as it does where the protocol is there,
/// and the next copy asks again.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn has_data_control() -> Option<bool> {
    data_control_of(wl_clipboard_rs::utils::is_primary_selection_supported())
}

/// What asking for the primary selection, which goes through that protocol, says of it.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn data_control_of(asked: Result<bool, wl_clipboard_rs::utils::PrimarySelectionCheckError>) -> Option<bool> {
    match asked {
        Ok(_) => Some(true),
        Err(wl_clipboard_rs::utils::PrimarySelectionCheckError::MissingProtocol) => Some(false),
        Err(_) => None,
    }
}

/// One copy under Wayland: `native` (the window's device, text alone) first when `native_first`,
/// else `primary` first; the other when that fails. Says whether `native` took it. Empty text (a
/// picture's HTML) goes to `primary` alone.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn wayland_write(
    native_first: bool,
    text: &str,
    native: impl Fn(&str) -> Result<(), String>,
    primary: impl FnOnce() -> Result<(), String>,
) -> (Result<(), String>, bool) {
    if native_first && !text.is_empty() {
        return match native(text) {
            Ok(()) => (Ok(()), true),
            Err(native) => (primary().map_err(|primary| format!("{native}; {primary}")), false),
        };
    }
    let primary = primary();
    let native_used = primary.is_err() && !text.is_empty();
    (finish_wayland_write(primary, text, native), native_used)
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn finish_wayland_write(primary: Result<(), String>, text: &str, fallback: impl FnOnce(&str) -> Result<(), String>) -> Result<(), String> {
    match primary {
        Ok(()) => Ok(()),
        Err(primary) if !text.is_empty() => fallback(text).map_err(|fallback| format!("{primary}; Wayland text fallback failed: {fallback}")),
        Err(primary) => Err(primary),
    }
}

/// The HTML to paste out of what the clipboard held: none when it comes to nothing or to more
/// than the engine takes.
fn html_of(html: &str) -> Option<String> {
    let html = fragment(html);
    if html.trim().is_empty() || html.len() > MAX_HTML {
        return None;
    }
    // Windows' own reader (`clipboard-win`) already hands over the fragment alone: a spreadsheet's
    // rows with no table around them, which would paste as loose lines of text. (One cell goes on
    // as it came: the engine makes text in the line of it, #3249.)
    // (Unless that alone would make it more than the engine takes: then as it came.)
    const AROUND: usize = "<table></table>".len();
    let wrap = loose_rows(&html) && !one_cell(&html) && html.len().saturating_add(AROUND) <= MAX_HTML;
    Some(if wrap { format!("<table>{html}</table>") } else { html.into_owned() })
}

/// Rows or cells of a table, first thing (a table inside a cell is still a cell's, and a comment is
/// nothing).
fn loose_rows(html: &str) -> bool {
    let mut html = html.trim_start();
    while let Some(comment) = html.strip_prefix("<!--") {
        html = comment.split_once("-->").map_or("", |(_, after)| after.trim_start());
    }
    let name = tag_name(html);
    ["tr", "td", "th", "col", "colgroup", "tbody", "thead", "tfoot"].iter().any(|tag| name.eq_ignore_ascii_case(tag))
}

/// Whether the rows `html` hold one cell and no more, not counting those of a table inside it.
fn one_cell(html: &str) -> bool {
    let mut rest = html;
    let (mut cells, mut inside) = (0usize, 0usize);
    while let Some(tag) = next_tag(&mut rest) {
        match tag_name(tag).to_ascii_lowercase().as_str() {
            "table" => inside = inside.saturating_add(1),
            "/table" => inside = inside.saturating_sub(1),
            "td" | "th" if inside == 0 && cells == 1 => return false,
            "td" | "th" if inside == 0 => cells = 1,
            _ => {}
        }
    }
    cells == 1
}

/// The whole name of the tag `tag` starts with (`/table` for an end tag): `tr-x` is not `tr`.
/// Empty when it starts with no tag.
fn tag_name(tag: &str) -> &str {
    let Some(inside) = tag.strip_prefix('<') else { return "" };
    let slash = usize::from(inside.starts_with('/'));
    let end = inside.get(slash..).and_then(|name| name.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>'));
    end.and_then(|end| inside.get(..slash.saturating_add(end))).unwrap_or(inside)
}

/// What follows the text of `name`, an element whose text holds no tags (a script, a style sheet):
/// from its end tag on. Nothing when it never ends. None for any other element.
fn after_raw_text<'a>(name: &str, rest: &'a str) -> Option<&'a str> {
    const RAW: [&str; 8] = ["script", "style", "title", "textarea", "xmp", "iframe", "noembed", "noframes"];
    let raw = RAW.iter().find(|raw| raw.eq_ignore_ascii_case(name))?;
    let end = rest.match_indices("</").find_map(|(i, _)| {
        let from = rest.get(i..)?;
        tag_name(from).strip_prefix('/').is_some_and(|end| end.eq_ignore_ascii_case(raw)).then_some(from)
    });
    Some(end.unwrap_or_default())
}

/// The HTML itself out of what a clipboard hands over. Windows' "HTML Format" can come with its
/// header (`Version:0.9 StartHTML:… <html>… <!--StartFragment-->…<!--EndFragment-->…`): then
/// what was copied is the fragment between the markers, else everything from the first tag.
/// A spreadsheet (Excel) puts the markers inside its `<table>`, around the rows alone: then the
/// rows go back into that table's own start (its tag and columns), with none of its other rows.
fn fragment(html: &str) -> std::borrow::Cow<'_, str> {
    if !html.starts_with("Version:") {
        return html.into();
    }
    const START: &str = "<!--StartFragment-->";
    const END: &str = "<!--EndFragment-->";
    if let Some((at, from)) = html.find(START).map(|i| (i, i + START.len()))
        && let Some(to) = html.get(from..).and_then(|rest| rest.find(END)).map(|i| from + i)
    {
        return in_its_table(html, at, from, to).map_or_else(|| html.get(from..to).unwrap_or_default().into(), Into::into);
    }
    html.find('<').and_then(|i| html.get(i..)).unwrap_or_default().into()
}

/// The rows `[from, to)` inside the start of the table still open before the marker at `at` (its
/// `<table …>` tag and its columns, without its caption or its other rows), then `</table>`; none
/// when what is there is not rows, no table is open there, or it would be more than the engine
/// takes. One cell alone goes back into its table too, marked as a cell to be taken out of it once
/// it has been read there: what the table hides, or how it looks, is the cell's as well.
fn in_its_table(html: &str, at: usize, from: usize, to: usize) -> Option<String> {
    let rows = html.get(from..to)?;
    if !loose_rows(rows) {
        return None;
    }
    let head = open_table(html.get(..at)?)?;
    const CLOSE: &str = "</table>";
    let size = head.len().saturating_add(rows.len()).saturating_add(CLOSE.len());
    // (No room for the mark: the table all the same, never the cell without it.)
    let marked = one_cell(rows) && size.saturating_add(COPIED_CELL_MARK.len()) <= MAX_HTML;
    let mark = if marked { COPIED_CELL_MARK } else { "" };
    (size <= MAX_HTML).then(|| format!("{mark}{head}{rows}{CLOSE}"))
}

/// The start of the innermost table `html` leaves open: its tag and the columns before its first
/// row. A table in one of its cells that is closed again is not it, nor is anything inside a
/// `<template>`, which is not part of the page.
fn open_table(html: &str) -> Option<String> {
    /// A table left open so far.
    struct Open {
        head: String,
        /// Past its columns: a row or a cell has begun.
        rows: bool,
    }
    let mut open: Vec<Open> = Vec::new();
    let mut templates = 0usize;
    // How deep in SVG or MathML, where a `<template>` is no template.
    let mut foreign = 0usize;
    let mut rest = html;
    while let Some(tag) = next_tag(&mut rest) {
        match tag_name(tag).to_ascii_lowercase().as_str() {
            "template" if templates > 0 || foreign == 0 => templates = templates.saturating_add(1),
            "/template" => templates = templates.saturating_sub(1),
            _ if templates > 0 => {}
            "svg" | "math" if !tag.ends_with("/>") => foreign = foreign.saturating_add(1),
            "/svg" | "/math" => foreign = foreign.saturating_sub(1),
            "table" => {
                // (A table can't be in SVG or MathML: it ends them, as in a browser.)
                foreign = 0;
                open.push(Open { head: tag.to_owned(), rows: false });
            }
            "/table" => {
                open.pop();
            }
            "col" | "colgroup" | "/colgroup" => {
                if let Some(table) = open.last_mut().filter(|table| !table.rows) {
                    table.head.push_str(tag);
                }
            }
            "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" => {
                if let Some(table) = open.last_mut() {
                    table.rows = true;
                }
            }
            _ => {}
        }
    }
    open.pop().map(|table| table.head)
}

/// The next tag in `rest`, whole, which then goes on after it. Comments and the text of a script or
/// a style sheet are passed over, and a `>` in a quoted attribute doesn't end a tag. None at the end, or when a tag or a comment never ends.
fn next_tag<'a>(rest: &mut &'a str) -> Option<&'a str> {
    loop {
        let from = rest.get(rest.find('<')?..)?;
        if let Some(comment) = from.strip_prefix("<!--") {
            *rest = comment.split_once("-->")?.1;
            continue;
        }
        // (A `<` that starts no tag is text.)
        if !from.get(1..).is_some_and(|after| after.starts_with(|c: char| c == '/' || c == '!' || c == '?' || c.is_ascii_alphabetic())) {
            *rest = from.get(1..)?;
            continue;
        }
        let mut quote = None;
        let end = from.char_indices().find_map(|(i, c)| {
            match quote {
                Some(q) if q == c => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '>' => return Some(i.saturating_add(1)),
                None => {}
            }
            None
        })?;
        let (tag, after) = from.split_at_checked(end)?;
        *rest = after_raw_text(tag_name(tag), after).unwrap_or(after);
        return Some(tag);
    }
}

#[cfg(test)]
#[path = "clipboard_tests.rs"]
mod clipboard_tests;

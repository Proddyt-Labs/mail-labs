// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A folder tree to choose a folder from, with a search box over it, as Outlook's Choose a Folder
//! and Move Items show one (#2370, #1176): each account's folders under their parents, a folder with
//! subfolders opened or closed by its arrow (or the Right and Left keys), and typing narrows the
//! tree to the folders whose place or account matches, case and accents aside, with the folders
//! above each match still shown so that it is seen where it is. The arrow keys move the mark among
//! the folders shown, Enter and a double click choose; the dialog around it has OK and Cancel.
//! The keyboard can go to a folder that can't be chosen (Move Items' folder in view), so as to open
//! or close it, but that folder is never the one chosen, and nothing is chosen while a search is
//! still looking.
//!
//! Made for mailboxes of thousands of folders: only the rows in view are drawn, and a search
//! looks through at most [`SCAN_PER_FRAME`] folders a frame, going on in the next frames until it
//! has looked through all of them (the tree shows what it has found so far meanwhile).

use std::collections::HashSet;

use egui::{Key, Sense, Ui, pos2, vec2};
use mailcraft_model::Id;

use crate::ribbon::FolderRow;
use crate::theme::{Tokens, regular};

/// Most characters of the search box.
const QUERY_MAX: usize = 120;
/// Most folders a search looks through in one frame.
pub(crate) const SCAN_PER_FRAME: usize = 4_000;
/// A row's height.
const ROW: f32 = 26.0;
/// The space between two rows.
const GAP: f32 = 1.0;
/// From one row to the next: what the list is drawn with and what scrolling to a row counts.
pub(crate) const PITCH: f32 = ROW + GAP;
/// How far a level of the tree is set in.
const INDENT: f32 = 16.0;
/// The deepest level set in further; deeper ones are drawn at that depth.
const DEEPEST: usize = 12;

/// Which folders show their subfolders when the tree opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opened {
    /// Every folder (tests, and a list that wants everything open).
    #[cfg_attr(not(test), allow(dead_code))]
    All,
    /// Only those above this folder (and so it is in view), as Outlook's Move Items and Choose
    /// a Folder open on the folder in view or already chosen; every other folder is closed.
    Down(Option<Id>),
}

/// A line of the tree as shown: an account's name over its folders, or a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Heading(usize),
    Folder(usize),
}

/// The tree's state, kept while its dialog is open.
#[derive(Clone)]
pub(crate) struct FolderTree {
    rows: Vec<FolderRow>,
    /// Each row's parent row, by index.
    parent: Vec<Option<usize>>,
    /// Whether a row has subfolders.
    kids: Vec<bool>,
    /// Each row's account heading: the nearest row at or above it that has one.
    section: Vec<Option<usize>>,
    /// The folders whose subfolders are shown (when nothing is searched for).
    open: HashSet<Id>,
    /// Folders shown but not to be chosen (a move into the folder in view).
    fixed: HashSet<Id>,
    query: String,
    /// The search as folded, and its words; empty when there is none.
    wanted: String,
    words: Vec<String>,
    /// For a search: whether a row matches itself, and whether it is shown (it matches, or a
    /// folder under it does). Only the first `scanned` rows are looked at yet.
    hit: Vec<bool>,
    shown: Vec<bool>,
    scanned: usize,
    /// A search marks its first match once it has looked through every folder, unless a key or a
    /// click marked a folder meanwhile (#2376 review).
    mark_first: bool,
    /// The folder the keyboard is on. It may be one of `fixed` (to open or close it), but then it
    /// isn't the folder chosen: [`FolderTree::marked`] is.
    marked: Option<Id>,
    /// The lines shown: made again when the tree changes or a search starts, and added to as a
    /// search looks through the next folders, so that a frame's work goes with the folders it
    /// looks at, never with all of them (#2376 review).
    lines: Vec<Line>,
    stale: bool,
    /// Scroll to the folder the keyboard is on at the next frame (it went there, or the tree opened).
    reveal: bool,
    /// Where the tree opens scrolled to when no folder is marked: the folder [`Opened::Down`]
    /// opens the way to (Move Items' folder in view), which needn't be one that can be chosen.
    /// Only at the first frame.
    aim: Option<Id>,
    /// Where Down and Up start from while no folder is marked: the same folder, kept after the
    /// first frame, so that the keys go on from the folder the tree opened at (#2376 review).
    start: Option<Id>,
    /// The list's scroll offset and height at the last frame.
    view: (f32, f32),
    /// More than one mailbox's folders: each tree has its account's name above it.
    several: bool,
    /// The search box takes the keyboard at the first frame, so that typing searches at once.
    focus: bool,
    /// Rows [`FolderTree::refresh`] went through to make the lines shown again, for tests.
    #[cfg(test)]
    walked: usize,
}

impl FolderTree {
    /// A tree of `rows` (in tree order, as [`crate::ribbon::folder_rows`] makes them), `opened`
    /// so, with the keyboard on `marked` and that folder scrolled to. The folders of `fixed` are
    /// shown and can't be chosen: one of them given as `marked` is only where the keyboard starts.
    pub(crate) fn new(rows: Vec<FolderRow>, opened: Opened, marked: Option<Id>, fixed: HashSet<Id>) -> FolderTree {
        let n = rows.len();
        // (A row's parent is the nearest row above it one level up; a heading starts afresh.)
        let mut parent = vec![None; n];
        let mut stack: Vec<usize> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            if r.heading.is_some() {
                stack.clear();
            }
            while stack.last().is_some_and(|&p| rows.get(p).is_some_and(|pr| pr.depth >= r.depth)) {
                stack.pop();
            }
            if let Some(slot) = parent.get_mut(i) {
                *slot = stack.last().copied();
            }
            stack.push(i);
        }
        let kids: Vec<bool> =
            (0..n).map(|i| rows.get(i + 1).is_some_and(|next| next.heading.is_none() && parent.get(i + 1).copied().flatten() == Some(i))).collect();
        let several = rows.first().is_some_and(|f| rows.iter().any(|r| r.account != f.account));
        let mut section = Vec::with_capacity(n);
        let mut heading = None;
        for (i, r) in rows.iter().enumerate() {
            if r.heading.is_some() {
                heading = Some(i);
            }
            section.push(heading);
        }
        let open: HashSet<Id> = match opened {
            Opened::All => rows.iter().enumerate().filter(|(i, _)| kids.get(*i).copied().unwrap_or(false)).map(|(_, r)| r.id).collect(),
            Opened::Down(to) => {
                let mut open = HashSet::new();
                if let Some(i) = to.and_then(|id| rows.iter().position(|r| r.id == id)) {
                    open_above(&rows, &parent, i, &mut open);
                }
                open
            }
        };
        let marked = marked.filter(|m| rows.iter().any(|r| r.id == *m));
        let aim = match opened {
            Opened::Down(to) => to.filter(|t| rows.iter().any(|r| r.id == *t)),
            Opened::All => None,
        };
        FolderTree {
            hit: vec![false; n],
            shown: vec![false; n],
            rows,
            parent,
            kids,
            section,
            open,
            fixed,
            query: String::new(),
            wanted: String::new(),
            words: Vec::new(),
            scanned: 0,
            mark_first: false,
            marked,
            lines: Vec::new(),
            stale: true,
            reveal: marked.is_some() || aim.is_some(),
            aim,
            start: aim,
            view: (0.0, 0.0),
            several,
            focus: true,
            #[cfg(test)]
            walked: 0,
        }
    }

    /// Every folder of the tree, in order: each with its depth and its place, for tests.
    #[cfg(test)]
    pub(crate) fn listed(&self) -> Vec<(Id, usize, String)> {
        self.rows.iter().map(|r| (r.id, r.depth, r.path.clone())).collect()
    }

    /// The folders shown now, in order, for tests.
    #[cfg(test)]
    pub(crate) fn shown_folders(&mut self) -> Vec<Id> {
        self.refresh();
        self.lines.iter().filter_map(|l| if let Line::Folder(i) = l { self.rows.get(*i).map(|r| r.id) } else { None }).collect()
    }

    /// The folder chosen now, what OK and Enter take: the folder marked, once the search has
    /// looked through every folder (until then a folder it will hide may still be marked), and
    /// never one that can't be chosen.
    pub(crate) fn marked(&self) -> Option<Id> {
        self.marked.filter(|m| self.searched() && !self.fixed.contains(m))
    }

    /// The folder the keyboard is on, which may be one that can't be chosen, for tests.
    #[cfg(test)]
    pub(crate) fn cursor(&self) -> Option<Id> {
        self.marked
    }

    /// Presses `key` with the search box not taking it, as in the list, for tests.
    #[cfg(test)]
    pub(crate) fn press(&mut self, key: Key) {
        self.refresh();
        self.keys(key == Key::ArrowDown, key == Key::ArrowUp, key == Key::ArrowRight, key == Key::ArrowLeft, false);
    }

    /// Marks `folder`, as a click on its row does; one that isn't shown or can't be chosen isn't.
    #[cfg(test)]
    pub(crate) fn mark(&mut self, folder: Id) -> bool {
        let can = self.shown_folders().contains(&folder) && !self.fixed.contains(&folder);
        if can {
            self.marked = Some(folder);
            self.mark_first = false;
            self.reveal = true;
        }
        can
    }

    /// Whether `folder` is one of the tree's and can be chosen, for tests.
    #[cfg(test)]
    pub(crate) fn offers(&self, folder: Id) -> bool {
        !self.fixed.contains(&folder) && self.rows.iter().any(|r| r.id == folder)
    }

    /// What the search box holds, for tests.
    #[cfg(test)]
    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    /// Searches for `text`, as typing it in the search box does: the search starts afresh, and
    /// marks its first match once it has looked through every folder (none for no search).
    pub(crate) fn search(&mut self, text: &str) {
        self.query = text.chars().filter(|c| !c.is_control()).take(QUERY_MAX).collect();
        self.restart();
    }

    /// Whether the search has looked through every folder.
    pub(crate) fn searched(&self) -> bool {
        self.wanted.is_empty() || self.scanned >= self.rows.len()
    }

    /// Opens or closes `folder`'s subfolders.
    pub(crate) fn set_open(&mut self, folder: Id, open: bool) {
        if open {
            self.open.insert(folder);
        } else {
            self.open.remove(&folder);
        }
        self.stale = true;
    }

    fn restart(&mut self) {
        self.wanted = mailcraft_model::words::fold(&self.query);
        self.words = mailcraft_model::words::words(&self.query);
        self.hit.iter_mut().for_each(|h| *h = false);
        self.shown.iter_mut().for_each(|h| *h = false);
        self.scanned = 0;
        self.mark_first = !self.wanted.is_empty();
        if self.wanted.is_empty() {
            // (The search cleared: the folder marked stays, in view, so the folders above it are
            // opened; the others stay as they were.)
            if let Some(i) = self.marked.and_then(|m| self.rows.iter().position(|r| r.id == m)) {
                open_above(&self.rows, &self.parent, i, &mut self.open);
            }
            self.reveal = self.marked.is_some();
            self.stale = true;
        } else {
            // (Nothing is looked at yet, so nothing is shown: the frames that look add the lines.)
            self.lines.clear();
            self.stale = false;
        }
    }

    /// Looks through the next folders for the search, at most [`SCAN_PER_FRAME`] of them. Whether
    /// any are left to look through.
    pub(crate) fn scan(&mut self) -> bool {
        if self.searched() {
            return false;
        }
        let end = self.scanned.saturating_add(SCAN_PER_FRAME).min(self.rows.len());
        let mut newly = Vec::new();
        for i in self.scanned..end {
            let Some(r) = self.rows.get(i) else { break };
            if r.matches(&self.wanted, &self.words) {
                if let Some(h) = self.hit.get_mut(i) {
                    *h = true;
                }
                // Shown, and the folders above it (they come before it, so they are looked at).
                newly.clear();
                let mut at = Some(i);
                for _ in 0..=self.rows.len() {
                    let Some(j) = at else { break };
                    match self.shown.get_mut(j) {
                        Some(s) if !*s => *s = true,
                        _ => break,
                    }
                    newly.push(j);
                    at = self.parent.get(j).copied().flatten();
                }
                // They go after every line shown: the topmost of them had nothing shown under it
                // yet, and what comes after its folders hasn't been looked at. (A list made again
                // at the next frame anyway is left to that.)
                if !self.stale {
                    for j in newly.iter().rev() {
                        self.push_line(*j);
                    }
                }
            }
        }
        self.scanned = end;
        if self.searched() && std::mem::take(&mut self.mark_first) {
            let first = (0..self.rows.len())
                .find(|&i| self.hit.get(i).copied().unwrap_or(false) && self.rows.get(i).is_some_and(|r| !self.fixed.contains(&r.id)));
            self.marked = first.and_then(|i| self.rows.get(i)).map(|r| r.id);
            self.reveal = true;
        }
        if self.searched() && !self.stale {
            self.drop_hidden_mark();
        }
        !self.searched()
    }

    /// Makes the lines shown again, when something changed. While searching, only the folders
    /// looked at so far are gone through.
    fn refresh(&mut self) {
        if !self.stale {
            return;
        }
        self.stale = false;
        self.lines.clear();
        if !self.wanted.is_empty() {
            for i in 0..self.scanned.min(self.rows.len()) {
                #[cfg(test)]
                {
                    self.walked += 1;
                }
                if self.shown.get(i).copied().unwrap_or(false) {
                    self.push_line(i);
                }
            }
        } else {
            let mut closed_at: Option<usize> = None;
            for i in 0..self.rows.len() {
                #[cfg(test)]
                {
                    self.walked += 1;
                }
                let Some(r) = self.rows.get(i) else { break };
                if r.heading.is_some() {
                    closed_at = None;
                }
                if closed_at.is_some_and(|d| r.depth > d) {
                    continue;
                }
                closed_at = (self.kids.get(i).copied().unwrap_or(false) && !self.open.contains(&r.id)).then_some(r.depth);
                self.push_line(i);
            }
        }
        self.drop_hidden_mark();
    }

    /// Adds row `i` after the lines shown, under its account's name when the tree has several
    /// and the line before it is another account's (or there is none).
    fn push_line(&mut self, i: usize) {
        let section = self.section.get(i).copied().flatten();
        if self.several
            && let Some(h) = section
        {
            let last = match self.lines.last() {
                Some(Line::Heading(at)) => Some(*at),
                Some(Line::Folder(at)) => self.section.get(*at).copied().flatten(),
                None => None,
            };
            if last != Some(h) {
                self.lines.push(Line::Heading(h));
            }
        }
        self.lines.push(Line::Folder(i));
    }

    /// A folder that is no longer shown isn't marked (once the search has looked everywhere).
    fn drop_hidden_mark(&mut self) {
        if self.searched()
            && let Some(m) = self.marked
            && !self.lines.iter().any(|l| matches!(l, Line::Folder(i) if self.rows.get(*i).is_some_and(|r| r.id == m)))
        {
            self.marked = None;
        }
    }

    /// Rows [`FolderTree::refresh`] went through so far, for tests.
    #[cfg(test)]
    pub(crate) fn walked(&self) -> usize {
        self.walked
    }

    /// The lines as [`FolderTree::refresh`] makes them afresh, the lines shown then put back,
    /// for tests: what a search added frame by frame must be the same.
    #[cfg(test)]
    pub(crate) fn lines_afresh(&mut self) -> (Vec<(bool, usize)>, Vec<(bool, usize)>) {
        let flat = |lines: &[Line]| {
            lines
                .iter()
                .map(|l| match l {
                    Line::Heading(h) => (true, *h),
                    Line::Folder(i) => (false, *i),
                })
                .collect::<Vec<_>>()
        };
        self.refresh();
        let added = flat(&self.lines);
        let (kept, marked) = (std::mem::take(&mut self.lines), self.marked);
        self.stale = true;
        self.refresh();
        let afresh = flat(&self.lines);
        (self.lines, self.marked) = (kept, marked);
        (added, afresh)
    }

    /// The search box and the tree, at most `height` high. `enter` is the frame's Enter for the
    /// dialog. The folder chosen (by Enter or a double click), if one was.
    pub(crate) fn ui(&mut self, ui: &mut Ui, t: &Tokens, height: f32, enter: bool) -> Option<Id> {
        let resp =
            ui.add(egui::TextEdit::singleline(&mut self.query).hint_text(tl!("Search folders")).char_limit(QUERY_MAX).desired_width(f32::INFINITY));
        let resp = crate::text_menu::field(resp);
        crate::text_menu::hold(&resp);
        if std::mem::take(&mut self.focus) {
            resp.request_focus();
        }
        let typing = resp.has_focus();
        if resp.changed() {
            let text = self.query.clone();
            self.search(&text);
        }
        if self.scan() {
            ui.ctx().request_repaint();
        }
        self.refresh();
        let searching = !self.wanted.is_empty();
        let (down, up, right, left) =
            ui.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::ArrowLeft)));
        if down || up || right || left {
            self.keys(down, up, right, left, typing);
        }
        let mut chosen = None;
        let mut toggle = None;
        let lines = self.lines.len();
        let mut area = egui::ScrollArea::vertical().id_salt("folder_tree").max_height(height).auto_shrink([false, true]);
        let aim = self.aim.take();
        if std::mem::take(&mut self.reveal)
            && let Some(m) = self.marked.or(aim)
            && let Some(at) = self.lines.iter().position(|l| matches!(l, Line::Folder(i) if self.rows.get(*i).is_some_and(|r| r.id == m)))
        {
            let y = at as f32 * PITCH;
            let (offset, seen) = self.view;
            let seen = if seen > 0.0 { seen } else { height };
            let to = if y < offset {
                y
            } else if y + ROW > offset + seen {
                y + ROW - seen
            } else {
                offset
            };
            area = area.vertical_scroll_offset(to.max(0.0));
        }
        // (The rows' spacing is set before the list, which reads it to place the rows in view, so
        // that they are drawn, and scrolled to, a `PITCH` apart whatever the dialog's spacing.)
        let out = ui
            .scope(|ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, GAP);
                area.show_rows(ui, ROW, lines, |ui, range| {
                    for line in range.filter_map(|n| self.lines.get(n).copied()) {
                        match line {
                            Line::Heading(h) => {
                                let Some(heading) = self.rows.get(h).and_then(|r| r.heading.clone()) else { continue };
                                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &heading));
                                crate::theme::paint_clipped(
                                    ui.painter(),
                                    pos2(r.min.x + 10.0, r.center().y),
                                    (r.max.x - r.min.x - 20.0).max(40.0),
                                    &heading,
                                    crate::theme::bold(12.0),
                                    t.text_dim,
                                );
                            }
                            Line::Folder(i) => {
                                let Some(row) = self.rows.get(i) else { continue };
                                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                                let can = !self.fixed.contains(&row.id);
                                let marked = self.marked == Some(row.id);
                                let has_kids = self.kids.get(i).copied().unwrap_or(false);
                                // (Shown open while searching: the matches under it are.)
                                let is_open = searching || self.open.contains(&row.id);
                                // (Its name, its account when there are several, whether it is marked and
                                // whether it can be, for a screen reader.)
                                let said = if self.several { format!("{} - {}", row.path, row.account) } else { row.path.clone() };
                                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListBoxOption, can, &said));
                                ui.ctx().accesskit_node_builder(resp.id, |node| {
                                    node.set_selected(marked && can);
                                    if has_kids {
                                        node.set_expanded(is_open);
                                    }
                                });
                                if marked && can {
                                    ui.painter().rect_filled(r, 4.0, t.selection);
                                } else if marked {
                                    // (The keyboard is on a folder that can't be chosen: outlined, not filled.)
                                    ui.painter().rect_stroke(r, 4.0, egui::Stroke::new(1.0, t.selection_edge), egui::StrokeKind::Inside);
                                } else if can && resp.hovered() {
                                    ui.painter().rect_filled(r, 4.0, t.hover);
                                }
                                let x = r.min.x + 6.0 + INDENT * row.depth.min(DEEPEST) as f32;
                                // The arrow that opens or closes it, drawn.
                                let arrow = egui::Rect::from_min_size(pos2(x, r.min.y), vec2(INDENT, ROW));
                                if has_kids {
                                    let c = arrow.center();
                                    let ink = if searching { t.text_disabled } else { t.text_dim };
                                    let points = if is_open {
                                        vec![pos2(c.x - 4.0, c.y - 2.0), pos2(c.x + 4.0, c.y - 2.0), pos2(c.x, c.y + 3.0)]
                                    } else {
                                        vec![pos2(c.x - 2.0, c.y - 4.0), pos2(c.x + 3.0, c.y), pos2(c.x - 2.0, c.y + 4.0)]
                                    };
                                    ui.painter().add(egui::Shape::convex_polygon(points, ink, egui::Stroke::NONE));
                                }
                                let text_x = arrow.max.x + 4.0;
                                let ink = if can { t.text } else { t.text_disabled };
                                crate::theme::paint_clipped(
                                    ui.painter(),
                                    pos2(text_x, r.center().y),
                                    (r.max.x - text_x - 10.0).max(40.0),
                                    &row.name,
                                    regular(13.0),
                                    ink,
                                );
                                let on_arrow = resp.interact_pointer_pos().is_some_and(|p| arrow.contains(p));
                                if has_kids && !searching && resp.clicked() && on_arrow {
                                    toggle = Some((row.id, !is_open));
                                } else if can && resp.double_clicked() {
                                    // (Chosen as OK and Enter choose: nothing while a search is still looking.)
                                    self.marked = Some(row.id);
                                    self.mark_first = false;
                                    chosen = self.marked();
                                } else if can && resp.clicked() {
                                    self.marked = Some(row.id);
                                    self.mark_first = false;
                                }
                            }
                        }
                    }
                    if lines == 0 {
                        let said = if self.searched() { tl!("No folders match") } else { tl!("Searching…") };
                        ui.label(egui::RichText::new(said).color(t.text_dim));
                    }
                })
            })
            .inner;
        self.view = (out.state.clamped_offset().y, out.inner_rect.height());
        if let Some((id, open)) = toggle {
            self.set_open(id, open);
            // (At once, not next frame: a folder the click hid is no longer marked, so Enter in the
            // same frame doesn't choose it.)
            self.refresh();
        }
        if chosen.is_none() && enter {
            chosen = self.marked();
        }
        chosen
    }

    /// The arrow keys: Down and Up go to the next or the folder before among those shown (also to
    /// one that can't be chosen, so as to open or close it); Right opens the folder the keyboard is
    /// on, Left closes it or goes up to the folder above, as in a tree, not while the search box
    /// takes them to move in its text (`typing` with text in it), nor while searching.
    fn keys(&mut self, down: bool, up: bool, right: bool, left: bool, typing: bool) {
        let searching = !self.wanted.is_empty();
        if down || up {
            let shown: Vec<usize> = self.lines.iter().filter_map(|l| if let Line::Folder(i) = l { Some(*i) } else { None }).collect();
            if let Some(last) = shown.len().checked_sub(1) {
                // (With nothing marked, from the folder the tree opened at, where it is shown.)
                let at = self.marked.or(self.start).and_then(|m| shown.iter().position(|i| self.rows.get(*i).is_some_and(|r| r.id == m)));
                let next = match (at, down) {
                    (None, true) => 0,
                    (None, false) => last,
                    (Some(i), true) => {
                        if i >= last {
                            0
                        } else {
                            i.saturating_add(1)
                        }
                    }
                    (Some(i), false) => i.checked_sub(1).unwrap_or(last),
                };
                self.marked = shown.get(next).and_then(|i| self.rows.get(*i)).map(|r| r.id);
                self.mark_first = false;
                self.reveal = true;
            }
        }
        if (right || left)
            && !searching
            && (!typing || self.query.is_empty())
            && let Some(i) = self.marked.and_then(|m| self.rows.iter().position(|r| r.id == m))
            && let Some(id) = self.rows.get(i).map(|r| r.id)
        {
            let has_kids = self.kids.get(i).copied().unwrap_or(false);
            if right && has_kids {
                self.set_open(id, true);
            } else if left && has_kids && self.open.contains(&id) {
                self.set_open(id, false);
            } else if left && let Some(p) = self.parent.get(i).copied().flatten().and_then(|p| self.rows.get(p)) {
                self.marked = Some(p.id);
                self.mark_first = false;
                self.reveal = true;
            }
            self.refresh();
        }
    }
}

/// Opens the folders above row `i` (not `i` itself), so that it is shown.
fn open_above(rows: &[FolderRow], parent: &[Option<usize>], i: usize, open: &mut HashSet<Id>) {
    let mut at = parent.get(i).copied().flatten();
    // (Each step goes up a row, so this ends; bounded all the same.)
    for _ in 0..rows.len() {
        let Some(i) = at else { break };
        if let Some(r) = rows.get(i) {
            open.insert(r.id);
        }
        at = parent.get(i).copied().flatten();
    }
}

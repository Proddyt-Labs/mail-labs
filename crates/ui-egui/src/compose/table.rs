// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Layout of the table objects of a message, and typing in one of their cells.

use std::sync::Arc;

use egui::{
    Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2,
    text::{CCursorRange, Galley, LayoutJob},
    vec2,
};
use mailcraft_model::rich::{CellAlignment, PastedTable, Style, TableCell};

use crate::raised::Pieces;
use crate::theme::Tokens;

const PADDING: f32 = 4.0;
const MIN_ROW: f32 = 24.0;
/// A press this close to the table's outline takes the table, not a cell.
const EDGE: f32 = 3.0;

struct Cell {
    /// Its row, and its place among the cells of that row.
    row: usize,
    index: usize,
    rect: Rect,
    text: Arc<Galley>,
    background: Option<Color32>,
}

/// The text of `cell` as it is drawn, not yet wrapped, its superscripts and subscripts, and its
/// background.
fn cell_job(cell: &TableCell, tokens: &Tokens, fonts: &mut crate::fonts::Chooser) -> (LayoutJob, Option<Pieces>, Option<Color32>) {
    let mut rises = Vec::new();
    let mut job = LayoutJob {
        halign: match cell.alignment {
            CellAlignment::Left => egui::Align::Min,
            CellAlignment::Center => egui::Align::Center,
            CellAlignment::Right => egui::Align::Max,
        },
        ..Default::default()
    };
    let background = cell.background.as_deref().and_then(mailcraft_model::rich::safe_color).and_then(|color| Color32::from_hex(&color).ok());
    let mut format = |style: &Style| {
        let style = style.clone().clean();
        let mut format = super::text_format(&style, false, tokens, fonts);
        let paper = if format.background != Color32::TRANSPARENT { format.background } else { background.unwrap_or(tokens.surface) };
        let ink = if style.link.is_some() {
            tokens.accent_text
        } else {
            style.color.as_deref().and_then(|c| Color32::from_hex(c).ok()).unwrap_or(tokens.text)
        };
        format.color =
            if tokens.high_contrast { crate::reading::colors::readable_strong(ink, paper) } else { crate::reading::colors::readable(ink, paper) };
        format.underline.color = format.color;
        format
    };
    for (i, line) in cell.lines.iter().enumerate() {
        if i > 0 {
            job.append("\n", 0.0, format(&Style::default()));
            rises.push((1, 0));
        }
        for run in line {
            job.append(&run.text, 0.0, format(&run.style));
            rises.push((run.text.chars().count(), crate::raised::rise(run.style.raised)));
        }
    }
    let raised = crate::raised::split(&mut job, &rises);
    (job, raised, background)
}

/// The text of a cell laid out, its superscripts and subscripts where they belong.
fn lay_cell(fonts: &mut egui::epaint::text::FontsView<'_>, job: LayoutJob, raised: Option<&Pieces>) -> Arc<Galley> {
    let laid = fonts.layout_job(job);
    match raised {
        Some(pieces) => crate::raised::lay_again(fonts, &laid, pieces, None),
        None => laid,
    }
}

/// A frame of typing in the cell `(row, index)` shown at `rect`: a text box over it, looking as
/// the cell does. `click` puts the caret there. The text when it changed, and the box's answer.
pub(super) fn edit_cell(
    ui: &mut egui::Ui,
    id: egui::Id,
    table: &PastedTable,
    (row, index): (usize, usize),
    rect: Rect,
    click: Option<Pos2>,
    tokens: &Tokens,
) -> Option<(Option<String>, egui::Response)> {
    let cell = table.rows().get(row)?.get(index)?;
    let mut text = table.cell_text(row, index)?;
    let align = match cell.alignment {
        CellAlignment::Left => egui::Align::Min,
        CellAlignment::Center => egui::Align::Center,
        CellAlignment::Right => egui::Align::Max,
    };
    let paper = cell.background.as_deref().and_then(|c| Color32::from_hex(c).ok()).unwrap_or(tokens.surface);
    ui.painter().rect(rect, 0.0, paper, Stroke::new(1.5, tokens.accent), StrokeKind::Inside);
    let mut layouter = |ui: &egui::Ui, typed: &dyn egui::TextBuffer, wrap: f32| {
        // The look the new text will have once it is in the table.
        let shown = table.with_cell_text(row, index, typed.as_str());
        let mut fonts = crate::fonts::Chooser::new(ui.ctx());
        let cell = shown.as_ref().and_then(|t| t.rows().get(row)?.get(index));
        let (mut job, mut raised) = cell.map(|c| cell_job(c, tokens, &mut fonts)).map(|(job, raised, _)| (job, raised)).unwrap_or_default();
        fonts.finish(ui.ctx());
        if job.text != typed.as_str() {
            job = LayoutJob::simple(typed.as_str().to_owned(), egui::FontId::proportional(super::BASE_SIZE), tokens.text, wrap);
            raised = None;
        }
        // Each line keeps the cell's alignment, as it has in the table: the box places the lines
        // as a whole by the same alignment.
        job.halign = align;
        job.wrap.max_width = wrap;
        ui.fonts_mut(|f| lay_cell(f, job, raised.as_ref()))
    };
    let inner = rect.shrink(PADDING);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    let mut out = egui::TextEdit::multiline(&mut text)
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .desired_width(inner.width())
        .desired_rows(1)
        .align(egui::Align2([align, egui::Align::Min]))
        .layouter(&mut layouter)
        .show(&mut child);
    if let Some(click) = click {
        // (A centred or right-aligned galley's rows begin left of its origin: the box drew it so.)
        let at = out.galley.cursor_from_pos(click - out.galley_pos + vec2(out.galley.rect.left(), 0.0));
        out.state.cursor.set_char_range(Some(CCursorRange::one(at)));
        out.state.store(ui.ctx(), id);
    }
    let response = out.response.response.clone();
    Some((response.changed().then_some(text), response))
}

/// Room kept at a cell's right for the paragraph mark, so a right-aligned line does not end
/// where the clip cuts the mark off. None while marks are off.
const MARK_ROOM: f32 = 16.0;

pub(super) struct TableLayout {
    pub size: Vec2,
    cells: Vec<Cell>,
    plain: Option<Arc<Galley>>,
    mark_room: f32,
}

impl TableLayout {
    pub fn plain(ctx: &egui::Context, table: &PastedTable, tokens: &Tokens, room: f32) -> Self {
        let mut job = LayoutJob::default();
        job.wrap.max_width = room;
        // Plain text is drawn in the window's own fonts (#582).
        job.append(&table.plain(), 0.0, super::text_format(&Style::default(), true, tokens, &mut crate::fonts::Chooser::none()));
        let text = ctx.fonts_mut(|f| f.layout_job(job));
        Self { size: text.size(), cells: Vec::new(), plain: Some(text), mark_room: 0.0 }
    }

    pub fn new(ctx: &egui::Context, table: &PastedTable, tokens: &Tokens, room: f32, marks: bool) -> Self {
        let mark_room = if marks { MARK_ROOM } else { 0.0 };
        let columns = usize::from(table.columns());
        let mut occupied = vec![0; columns];
        let mut widths = vec![24.0_f32; columns];
        let mut heights = vec![MIN_ROW; table.rows().len()];
        let mut cells = Vec::new();
        // One chooser for the table: a cell's family is looked up once, and what isn't here yet is
        // asked for once, at the end (#1493).
        let mut fonts = crate::fonts::Chooser::new(ctx);
        for (row_index, row) in table.rows().iter().enumerate() {
            let mut column = 0;
            for (index, cell) in row.iter().enumerate() {
                while occupied.get(column).is_some_and(|end| *end > row_index) {
                    column += 1;
                }
                if column >= columns {
                    break;
                }
                let end_column = (column + usize::from(cell.colspan)).min(columns);
                let end_row = (row_index + usize::from(cell.rowspan)).min(table.rows().len());
                if end_column <= column || end_row <= row_index {
                    continue;
                }
                let (job, raised, background) = cell_job(cell, tokens, &mut fonts);
                // The paragraph mark needs room at the right. Without it, a right-aligned token
                // is shifted into the clip and its first characters are cut off.
                let wanted = ctx.fonts_mut(|f| f.layout_job(job.clone()).size().x).min(440.0) + 2.0 * PADDING + mark_room;
                let per_column = wanted / (end_column - column) as f32;
                for (slot, width) in occupied.iter_mut().zip(&mut widths).take(end_column).skip(column) {
                    *slot = (*slot).max(end_row);
                    *width = width.max(per_column);
                }
                cells.push(((row_index, index), end_row, column, end_column, job, raised, background));
                column = end_column;
            }
        }
        fonts.finish(ctx);
        let total = widths.iter().sum::<f32>();
        let scale = (room / total).min(1.0);
        widths.iter_mut().for_each(|w| *w *= scale);
        let edges = |sizes: &[f32]| {
            std::iter::once(0.0)
                .chain(sizes.iter().scan(0.0, |sum, size| {
                    *sum += size;
                    Some(*sum)
                }))
                .collect::<Vec<_>>()
        };
        let xs = edges(&widths);
        let mut laid = Vec::new();
        for ((row, index), end_row, column, end_column, mut job, raised, background) in cells {
            let (Some(&left), Some(&right)) = (xs.get(column), xs.get(end_column)) else { continue };
            job.wrap.max_width = (right - left - 2.0 * PADDING - mark_room).max(1.0);
            let text = ctx.fonts_mut(|f| lay_cell(f, job, raised.as_ref()));
            let Some(spanned) = heights.get_mut(row..end_row) else { continue };
            let missing = (text.size().y + 2.0 * PADDING - spanned.iter().sum::<f32>()).max(0.0);
            if let Some(last) = spanned.last_mut() {
                *last += missing;
            }
            laid.push(((row, index), end_row, left, right, text, background));
        }
        let ys = edges(&heights);
        let cells = laid
            .into_iter()
            .filter_map(|((row, index), end_row, left, right, text, background)| {
                let rect = Rect::from_min_max(pos2(left, *ys.get(row)?), pos2(right, *ys.get(end_row)?));
                Some(Cell { row, index, rect, text, background })
            })
            .collect();
        Self { size: vec2(total * scale, heights.iter().sum()), cells, plain: None, mark_room }
    }

    /// The cell (row, place in it) under `local`, from the table's top left corner; none on the
    /// table's outline, or in a table drawn as plain text.
    pub fn cell_at(&self, local: Pos2) -> Option<(usize, usize)> {
        if !Rect::from_min_size(Pos2::ZERO, self.size).shrink(EDGE).contains(local) {
            return None;
        }
        self.cells.iter().find(|c| c.rect.contains(local)).map(|c| (c.row, c.index))
    }

    /// Where that cell is, from the table's top left corner.
    pub fn cell_rect(&self, (row, index): (usize, usize)) -> Option<Rect> {
        self.cells.iter().find(|c| c.row == row && c.index == index).map(|c| c.rect)
    }

    /// The cell after `at` (or before it), in reading order, around the ends.
    pub fn next_cell(&self, (row, index): (usize, usize), back: bool) -> Option<(usize, usize)> {
        let here = self.cells.iter().position(|c| c.row == row && c.index == index)?;
        let step = if back { self.cells.len().saturating_sub(1) } else { 1 };
        self.cells.get(here.saturating_add(step).checked_rem(self.cells.len())?).map(|c| (c.row, c.index))
    }

    pub fn paint(&self, painter: &Painter, at: Pos2, tokens: &Tokens, marks: Option<Color32>) {
        if let Some(text) = &self.plain {
            painter.galley(at, text.clone(), tokens.text);
            return;
        }
        for cell in &self.cells {
            let rect = cell.rect.translate(at.to_vec2());
            if let Some(background) = cell.background {
                painter.rect_filled(rect, 0.0, background);
            }
            painter.rect_stroke(rect, 0.0, Stroke::new(1.0, tokens.border), StrokeKind::Inside);
            let x = match cell.text.job.halign {
                egui::Align::Min => rect.left() + PADDING,
                egui::Align::Center => rect.center().x,
                egui::Align::Max => rect.right() - PADDING - self.mark_room,
            };
            let origin = pos2(x, rect.top() + PADDING);
            let cell_painter = painter.with_clip_rect(rect);
            cell_painter.galley(origin, cell.text.clone(), tokens.text);
            if marks.is_some() {
                // The text's own ink, checked against this cell. A blue mark on a blue cell
                // (the light theme's blue is a colour a pasted cell can ask for) would disappear.
                let paper = cell.background.unwrap_or(tokens.surface);
                super::paint_galley_marks(&cell_painter, &cell.text, origin, cell_mark_ink(tokens, paper), &[]);
            }
        }
    }
}

/// The ink of a formatting mark in a cell: the text colour, made readable on `paper`.
pub(super) fn cell_mark_ink(tokens: &Tokens, paper: Color32) -> Color32 {
    if tokens.high_contrast {
        crate::reading::colors::readable_strong(tokens.text, paper)
    } else {
        crate::reading::colors::readable(tokens.text, paper)
    }
}

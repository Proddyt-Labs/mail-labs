// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The daily task list (#2839): in the day, work-week and week views a row under the whole days,
//! and in the month the rows a day's cell has free under its events, with the to-dos that are
//! due on each day in view. A to-do that is not complete and is due on
//! a day in view is on that day, in red once that day is past. Any to-do with a due date is
//! shown, whatever account or list it is in. A double click opens the to-do's form; `+n more`
//! opens Tasks.
//!
//! The row is there only while a to-do falls on a day in view, so a calendar without to-dos looks
//! as it did; in the month, a day with no row free says how many to-dos it has beside its number.

use std::collections::BTreeMap;

use egui::{Rect, Sense, Stroke, Ui, pos2, vec2};
use mailcraft_engine::TaskFilter;
use mailcraft_model::{Id, Importance, Mailbox, Task};
use mailcraft_time::Date;
use serde_json::json;

use super::{BAR_H, GUTTER_W, Grid, MAX_TITLE, NUM_H, clip_text, opens};
use crate::theme::{paint_clipped, regular, semibold};
use crate::{MailApp, icons};

/// Height of one to-do's line in the row.
const LINE_H: f32 = 18.0;
/// The most to-dos of one day that are kept to be drawn or named; how many more it has is still
/// counted. More than a month cell has rows for, and than a count names under the pointer.
const MAX_PER_DAY: usize = 100;
/// Width of a month day's count of to-dos.
const COUNT_W: f32 = 40.0;

/// A to-do as the row shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DueTask {
    pub(super) id: Id,
    pub(super) title: String,
    /// The day it is due, which it is drawn on.
    pub(super) day: Date,
    pub(super) overdue: bool,
    pub(super) high: bool,
}

/// The to-dos due on the days in view: the first of each day's, and how many each day has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Due {
    pub(super) tasks: Vec<DueTask>,
    totals: BTreeMap<Date, usize>,
}

/// One day's to-dos: the first of them, in order, and how many it has in all.
pub(super) struct DayTasks<'a> {
    pub(super) list: Vec<&'a DueTask>,
    pub(super) total: usize,
}

impl Due {
    pub(super) fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// The to-dos of `day`.
    pub(super) fn on(&self, day: Date) -> DayTasks<'_> {
        DayTasks { list: self.tasks.iter().filter(|task| task.day == day).collect(), total: self.totals.get(&day).copied().unwrap_or(0) }
    }
}

/// The to-dos that go on the days from `from` to `to`: each one not complete and due on one of
/// them, however many to-dos the mailbox holds. On a day, those of high importance come first,
/// then by title; a day keeps its first [`MAX_PER_DAY`], and counts the rest.
pub(super) fn due_on(mailbox: &Mailbox, from: Date, to: Date, today: Date) -> Due {
    let mut found: Vec<(&Task, Date)> = mailbox
        .tasks
        .values()
        .filter_map(|task| {
            let task: &Task = task;
            let day = task.due?;
            (!task.is_complete() && from <= day && day <= to).then_some((task, day))
        })
        .collect();
    let key = |(task, day): &(&Task, Date)| (*day, task.importance != Importance::High, task.title.trim().to_string(), task.id);
    found.sort_by_cached_key(key);
    let mut due = Due::default();
    for (task, day) in found {
        let total = due.totals.entry(day).or_insert(0);
        *total = total.saturating_add(1);
        if *total > MAX_PER_DAY {
            continue;
        }
        let title = clip_text(task.title.trim(), MAX_TITLE).to_string();
        due.tasks.push(DueTask { id: task.id, title, day, overdue: day < today, high: task.importance == Importance::High });
    }
    due
}

/// How many lines a day's column has: four in a single day, two otherwise. A day with more to-dos
/// than that shows one line fewer and `+n more` on the last.
fn lines_of(days: usize) -> usize {
    if days == 1 { 4 } else { 2 }
}

/// The row under the whole days, in every block of calendars: nothing when no to-do is due on
/// the days in view.
pub(super) fn row(app: &mut MailApp, ui: &mut Ui, g: &Grid, due: &Due) {
    if due.is_empty() || g.days.is_empty() {
        return;
    }
    let t = g.t;
    let lines = lines_of(g.days.len());
    let per_day: Vec<DayTasks<'_>> = g.days.iter().map(|day| due.on(*day)).collect();
    let used = per_day.iter().map(|day| day.total).max().unwrap_or(0).min(lines).max(1);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), used as f32 * LINE_H + 6.0), Sense::hover());
    let p = ui.painter().clone();
    let mut job = egui::text::LayoutJob::simple(tl!("Tasks").to_string(), regular(10.5), t.text_dim, GUTTER_W - 12.0);
    job.halign = egui::Align::RIGHT;
    let label = p.layout_job(job);
    p.galley(pos2(g.blocks.left() - 8.0, r.min.y + 3.0 + LINE_H / 2.0 - label.size().y / 2.0), label, t.text_dim);
    for k in 0..g.blocks.count {
        let cols = g.blocks.cols(k);
        for (i, (day, list)) in g.days.iter().zip(&per_day).enumerate() {
            let cell = cols.span(i, i, r.min.y, r.max.y);
            if *day == g.today {
                p.rect_filled(cell, 0.0, t.today);
            }
            p.vline(cell.min.x, r.y_range(), Stroke::new(1.0, t.border));
            let shown = if list.total > lines { lines - 1 } else { list.total };
            for (line, task) in list.list.iter().take(shown).enumerate() {
                let rect = line_rect(cell, line);
                task_line(app, ui, rect, task, k);
            }
            if list.total > shown {
                more(app, ui, line_rect(cell, shown), list, shown, more_id(k, i));
            }
        }
        if g.blocks.count > 1 {
            p.vline(cols.right(), r.y_range(), Stroke::new(1.0, t.border));
        }
    }
    p.hline(r.x_range(), r.max.y - 0.5, Stroke::new(1.0, t.border_strong));
}

fn line_rect(cell: Rect, line: usize) -> Rect {
    let top = cell.min.y + 3.0 + line as f32 * LINE_H;
    Rect::from_min_max(pos2(cell.min.x + 3.0, top), pos2(cell.max.x - 3.0, top + LINE_H - 2.0))
}

/// One to-do: a box, its title (red when its day is past, bold when important), its title in full under
/// the pointer, and its form on a double click.
fn task_line(app: &mut MailApp, ui: &Ui, rect: Rect, task: &DueTask, block: usize) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let resp = ui.interact(rect, ui.scope_id().with(("daily_task", task.id, block)), Sense::click());
    app.hit.add("dueTask", task.id, rect);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if resp.hovered() {
        p.rect_filled(rect, 3.0, t.hover);
    }
    let color = if task.overdue { t.overdue } else { t.text };
    let y = rect.center().y;
    let tick = Rect::from_center_size(pos2(rect.min.x + 8.0, y), vec2(9.0, 9.0));
    p.rect_stroke(tick, 2.0, Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
    let font = if task.high { semibold(11.5) } else { regular(11.5) };
    paint_clipped(&p, pos2(rect.min.x + 17.0, y), rect.width() - 20.0, &task.title, font, color);
    if opens(&resp) {
        let _ = app.run("ui.dialog", json!({"name": "editTask", "id": task.id}));
    } else if resp.hovered() {
        resp.on_hover_text(&task.title);
    }
}

/// What tells `+n more` (and a month day's count) of block `block`, day `day` apart in the hit
/// map: the time grid's from 0, the month's from 10 000.
fn more_id(block: usize, day: usize) -> u64 {
    u64::try_from(block.saturating_mul(100).saturating_add(day)).unwrap_or(u64::MAX)
}

/// The to-dos of one day in a cell of the month: a line each in the rows the cell has free under
/// its events (`top` is the first of them), the last saying `+n more` when they don't all fit.
/// With no row free, a count of them beside the day's number: at the cell's right, or left of
/// `beside` when the events' `+n more` is there (a cell with a single row); not when the line is
/// too short for both.
#[allow(clippy::too_many_arguments)]
pub(super) fn month_cell(
    app: &mut MailApp,
    ui: &Ui,
    cell: Rect,
    top: f32,
    pitch: f32,
    free: usize,
    tasks: &DayTasks<'_>,
    at: (usize, usize),
    place: Place,
) {
    let id = more_id(at.0, at.1).saturating_add(10_000);
    if free > 0 {
        let shown = if tasks.total > free { free - 1 } else { tasks.total };
        let line = |j: usize| {
            let y = top + j as f32 * pitch;
            Rect::from_min_max(pos2(cell.min.x + 3.0, y), pos2(cell.max.x - 3.0, y + BAR_H))
        };
        for (j, task) in tasks.list.iter().take(shown).enumerate() {
            task_line(app, ui, line(j), task, at.0);
        }
        if tasks.total > shown {
            more(app, ui, line(shown), tasks, shown, id);
        }
    } else if let Some(rect) = count_place(cell, place).filter(|_| tasks.total > 0) {
        count(app, ui, rect, tasks, id);
    }
}

/// What a month day's count of to-dos keeps clear of on the line with the day's number.
#[derive(Clone, Copy, Debug)]
pub(super) struct Place {
    /// Where the events' `+n more` starts, when it is on that line.
    pub(super) beside: Option<f32>,
    /// Where the day's number ends, its today pill included.
    pub(super) number_end: f32,
}

/// Where a month day's count of to-dos goes on the line with its number: at the cell's right, or
/// left of the events' `+n more`; none when that would touch the number.
pub(super) fn count_place(cell: Rect, place: Place) -> Option<Rect> {
    let right = place.beside.map_or(cell.max.x - 3.0, |x| x - 2.0);
    let left = right - COUNT_W;
    (left >= place.number_end + 2.0 && left >= cell.min.x + 24.0)
        .then(|| Rect::from_min_max(pos2(left, cell.min.y + 4.0), pos2(right, cell.min.y + NUM_H - 2.0)))
}

/// A task box and how many to-dos the day has, at the right of the line with its number; their
/// titles under the pointer, and Tasks on a click.
fn count(app: &mut MailApp, ui: &Ui, rect: Rect, tasks: &DayTasks<'_>, id: u64) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let resp = ui.interact(rect, ui.scope_id().with(("daily_task_count", id)), Sense::click());
    app.hit.add("dueTasksMore", id, rect);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 3.0, t.hover);
    }
    let color = if tasks.list.iter().any(|task| task.overdue) { t.overdue } else { t.text_dim };
    icons::paint(p, Rect::from_center_size(pos2(rect.min.x + 9.0, rect.center().y), vec2(12.0, 12.0)), "task", color, t.accent);
    paint_clipped(p, pos2(rect.min.x + 18.0, rect.center().y), rect.width() - 20.0, &tasks.total.to_string(), regular(10.5), color);
    let titles: Vec<&str> = tasks.list.iter().take(10).map(|task| task.title.as_str()).collect();
    let mut tip = titles.join("\n");
    if tasks.total > titles.len() {
        tip.push('\n');
        tip.push_str(&crate::i18n::fmt(tl!("+{n} more"), &[("n", &(tasks.total - titles.len()).to_string())]));
    }
    if resp.on_hover_text(tip).clicked() {
        open_tasks(app, &tasks.list);
    }
}

/// `+n more`, for a day's to-dos after the first `shown`: a click shows Tasks.
fn more(app: &mut MailApp, ui: &Ui, rect: Rect, tasks: &DayTasks<'_>, shown: usize, id: u64) {
    let count = tasks.total.saturating_sub(shown);
    let t = crate::theme::Tokens::get(ui.ctx());
    let resp = ui.interact(rect, ui.scope_id().with(("daily_task_more", id)), Sense::click());
    app.hit.add("dueTasksMore", id, rect);
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3.0, t.hover);
    }
    let text = crate::i18n::fmt(tl!("+{n} more"), &[("n", &count.to_string())]);
    paint_clipped(
        ui.painter(),
        pos2(rect.min.x + 5.0, rect.center().y),
        rect.width() - 8.0,
        &text,
        regular(10.5),
        if resp.hovered() { t.accent_text } else { t.text_dim },
    );
    if resp.clicked() {
        open_tasks(app, &tasks.list);
    }
}

/// Shows Tasks with `tasks` in its list: a filter that would hide them (Completed, say) goes back
/// to Active. The account Tasks shows is left alone: it is also where new to-dos go.
fn open_tasks(app: &mut MailApp, tasks: &[&DueTask]) {
    let today = app.session.today();
    let filtered = match app.session.view.task_filter {
        TaskFilter::Active | TaskFilter::All => false,
        TaskFilter::Completed => true,
        TaskFilter::Today => tasks.iter().any(|task| task.day > today),
        TaskFilter::Overdue => tasks.iter().any(|task| task.day >= today),
    };
    if filtered {
        let _ = app.run("view.taskFilter", json!({"value": "active"}));
    }
    let _ = app.run("view.tasks", json!({}));
}

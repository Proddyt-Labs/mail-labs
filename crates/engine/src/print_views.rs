// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calendar, contacts and tasks as documents to print (#32 part 2): each built as display
//! blocks (headings, paragraphs, tables), so they are laid out on pages as a message's body is.
//! What is printed is what the module shows: the calendar's days in view, the contacts the
//! People list holds, the tasks the Tasks list holds, in their order.

use mailcraft_html::{Block, BlockKind, Cell, Insets, Rgb, Row, Span, Table, VAlign};
use mailcraft_i18n::date::{self, Day};
use mailcraft_model::{Contact, Id, Importance, Task};
use mailcraft_print::Doc;
use mailcraft_time::{Date, Weekday};

use crate::print::Labels;
use crate::{CmdError, Session, cmd::fail};

/// The most days of the calendar one print takes.
pub const MAX_DAYS: i64 = 400;
/// The most contacts or tasks one print takes.
pub const MAX_ITEMS: usize = 5000;
/// The most appointments written in one day of a month.
const MAX_IN_A_DAY: usize = 8;
/// The most appointments written in one print, day by day or in a month; the days after say only how many.
const MAX_AGENDA: usize = 5000;
/// The most e-mail addresses, phones, addresses or web sites of one contact that are printed.
const MAX_LINES: usize = 50;
/// The most characters of a title, a place or a contact's field that are printed, and of notes.
const MAX_FIELD: usize = 500;
const MAX_NOTES: usize = 2000;

const MUTED: Rgb = Rgb(0x60, 0x60, 0x60);
const OUTSIDE: Rgb = Rgb(0xf4, 0xf4, 0xf4);
const HEADER: Rgb = Rgb(0xe9, 0xed, 0xf3);

/// How the calendar is printed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CalendarStyle {
    /// A grid of weeks for each month the days touch.
    Month,
    /// Each day with what happens on it, in order.
    #[default]
    Agenda,
}

/// Whether `o` is on `day`: the day it starts, and each later day it lasts into (one that ends at
/// midnight is not on the day after).
fn on_day(o: &mailcraft_model::Occurrence, day: Date) -> bool {
    let into_its_end = o.end.date == day && (o.end.hour, o.end.minute, o.end.second) != (0, 0, 0);
    o.day == day || (o.start.date <= day && (o.end.date > day || into_its_end))
}

/// `text` trimmed, at most `max` characters.
fn capped(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn day_of(d: Date) -> Day {
    Day { year: d.year, month: d.month, day: d.day, weekday: d.weekday().index() }
}

fn para(spans: Vec<Span>) -> Block {
    Block::new(BlockKind::Paragraph, spans)
}

fn text(t: impl Into<String>) -> Span {
    Span::plain(t)
}

fn muted(t: impl Into<String>) -> Span {
    Span { color: Some(MUTED), ..Span::plain(t) }
}

fn bold(t: impl Into<String>) -> Span {
    Span { bold: true, ..Span::plain(t) }
}

fn small(mut span: Span) -> Span {
    span.size = Some(12);
    span
}

fn cell(blocks: Vec<Block>) -> Cell {
    Cell { blocks, padding: Some(Insets { top: 4, right: 5, bottom: 4, left: 5 }), valign: Some(VAlign::Top), ..Cell::default() }
}

fn header_cell(label: &str) -> Cell {
    Cell { header: true, background: Some(HEADER), ..cell(vec![para(vec![text(label)])]) }
}

fn table(rows: Vec<Row>, columns: u16, border: bool) -> Block {
    let t = Table { rows, columns, layout: !border, border, outline: border, width: Some(mailcraft_html::Length::Percent(100)), ..Table::default() };
    Block::new(BlockKind::Table(t), Vec::new())
}

fn spaced(mut b: Block, space: u8) -> Block {
    b.space = space;
    b
}

impl Session {
    /// The calendar's days `from`–`to` as a document.
    pub fn print_calendar(&self, from: Date, to: Date, style: CalendarStyle, labels: &Labels) -> Result<Doc, CmdError> {
        if to < from {
            return Err(fail("the end is before the start"));
        }
        if from.days_until(to) >= MAX_DAYS {
            return Err(failed!("print at most {n} days of the calendar at a time", n = MAX_DAYS));
        }
        let lang = self.dated();
        let range = if from == to {
            date::long(&lang, day_of(from))
        } else {
            format!("{} – {}", date::long_without_weekday(&lang, day_of(from)), date::long_without_weekday(&lang, day_of(to)))
        };
        // A month is printed as its grid of whole weeks, and the shaded days of the months either
        // side are filled too, so what is read runs from the grid's first day to its last.
        let week_start = self.prefs.week_start;
        let (first_day, last_day) = match style {
            CalendarStyle::Agenda => (from, to),
            CalendarStyle::Month => (from.start_of_month().start_of_week(week_start), to.end_of_month().start_of_week(week_start).add_days(6)),
        };
        let occurrences = crate::cmd::calendar::occurrences(self, first_day, last_day);
        let mut blocks = Vec::new();
        match style {
            CalendarStyle::Agenda => {
                let mut first = true;
                let mut written = 0usize;
                // Counted, not stepped to `to`: a step past the calendar's last day stays on it.
                for n in 0..=from.days_until(to) {
                    let day = from.add_days(n);
                    let today: Vec<_> = occurrences.iter().filter(|o| on_day(o, day)).collect();
                    let heading = Block::new(BlockKind::Heading(3), vec![text(date::long(&lang, day_of(day)))]);
                    blocks.push(spaced(heading, if first { 0 } else { 2 }));
                    first = false;
                    if today.is_empty() {
                        blocks.push(para(vec![muted(labels.nothing.clone())]));
                    }
                    let mut rows = Vec::new();
                    // Past the cap a day says how many more it has, as a full day of a month does.
                    let room = MAX_AGENDA.saturating_sub(written);
                    let more = today.len().saturating_sub(room);
                    for o in today.into_iter().take(room) {
                        written = written.saturating_add(1);
                        let Some(e) = self.mailbox.event(o.event) else { continue };
                        let when =
                            if e.all_day { labels.all_day.clone() } else { format!("{} – {}", self.time_said(o.start), self.time_said(o.end)) };
                        let mut what = vec![bold(capped(&e.title, MAX_FIELD))];
                        if !e.location.trim().is_empty() {
                            what.push(muted(format!("  ·  {}", capped(&e.location, MAX_FIELD))));
                        }
                        rows.push(Row {
                            cells: vec![
                                Cell { width: Some(mailcraft_html::Length::Percent(28)), ..cell(vec![para(vec![muted(when)])]) },
                                cell(vec![para(what)]),
                            ],
                        });
                    }
                    if !rows.is_empty() {
                        blocks.push(table(rows, 2, false));
                    }
                    if more > 0 {
                        blocks.push(para(vec![muted(format!("+{more}"))]));
                    }
                }
            }
            CalendarStyle::Month => {
                let mut written = 0usize;
                let mut first = true;
                // Counted, as the days are: at most the months of `MAX_DAYS` days.
                let months = (i64::from(to.year) - i64::from(from.year)) * 12 + i64::from(to.month) - i64::from(from.month);
                for m in 0..=months {
                    let month = from.start_of_month().add_months(m as i32);
                    let heading = Block::new(BlockKind::Heading(2), vec![text(date::month_year(&lang, month.year, month.month))]);
                    blocks.push(spaced(heading, if first { 0 } else { 2 }));
                    first = false;
                    let names: Vec<Cell> = (0..7)
                        .map(|i| Cell {
                            width: Some(mailcraft_html::Length::Percent(14)),
                            ..header_cell(date::weekday_short(&lang, Weekday::from_index(i64::from(week_start.index()) + i).index()))
                        })
                        .collect();
                    let mut rows = vec![Row { cells: names }];
                    // The grid's cells counted from the month's first day: those before 0001-01-01
                    // or after 9999-12-31, which the calendar has not, are left empty.
                    let lead = (i64::from(month.weekday().index()) - i64::from(week_start.index())).rem_euclid(7);
                    let length = month.days_until(month.end_of_month()) + 1;
                    for week in 0..(lead + length + 6) / 7 {
                        let mut cells = Vec::new();
                        for i in 0..7 {
                            let n = week * 7 + i - lead;
                            let day = month.add_days(n);
                            if month.days_until(day) != n {
                                cells.push(Cell { background: Some(OUTSIDE), ..cell(Vec::new()) });
                                continue;
                            }
                            let mut lines = vec![para(vec![bold(day.day.to_string())])];
                            // An item on each of its days, as day by day has it: one that began
                            // before the range (a week's holiday) too.
                            let today: Vec<_> = occurrences.iter().filter(|o| on_day(o, day)).collect();
                            // At most a few in a day, and no more than day by day prints in all.
                            let room = MAX_IN_A_DAY.min(MAX_AGENDA.saturating_sub(written));
                            for o in today.iter().take(room) {
                                written = written.saturating_add(1);
                                let Some(e) = self.mailbox.event(o.event) else { continue };
                                let title = capped(&e.title, MAX_FIELD);
                                let line = if e.all_day || o.day != day { title } else { format!("{} {}", self.time_said(o.start), title) };
                                lines.push(para(vec![small(text(line))]));
                            }
                            let more = today.len().saturating_sub(room);
                            if more > 0 {
                                lines.push(para(vec![small(muted(format!("+{more}")))]));
                            }
                            let mut c = cell(lines);
                            if day.month != month.month || day < from || day > to {
                                c.background = Some(OUTSIDE);
                            }
                            cells.push(c);
                        }
                        rows.push(Row { cells });
                    }
                    blocks.push(table(rows, 7, true));
                }
            }
        }
        Ok(Doc { title: labels.calendar.clone(), fields: vec![(String::new(), range)], blocks, pictures: Default::default() })
    }

    /// The contacts `ids`, or those the People list shows, as a document.
    pub fn print_contacts(&self, ids: &[Id], labels: &Labels) -> Result<Doc, CmdError> {
        let listed = ids.is_empty();
        let ids: Vec<Id> = if listed { crate::cmd::people::sorted(self, &self.view.people_search) } else { ids.to_vec() };
        if ids.is_empty() {
            return Err(fail("there are no contacts to print"));
        }
        if ids.len() > MAX_ITEMS {
            return Err(failed!("print at most {n} contacts at a time", n = MAX_ITEMS));
        }
        let mut contacts = Vec::new();
        for id in &ids {
            contacts.push(self.mailbox.contact(*id).ok_or_else(|| failed!("no contact with id {id}", id = *id))?);
        }
        let mut blocks = Vec::new();
        // Arranged by categories, the list puts each under each of its categories: so does the print.
        if listed && self.view.people_sort == crate::PeopleSort::Categories {
            let (rows, names) = crate::list::items_by_category(self, contacts.iter().map(|c| (c.id, c.origin.account, c.categories.as_slice())));
            let mut heading: Option<Option<u32>> = None;
            // One under each of its categories: past the cap the print says how many more there are.
            let more = rows.len().saturating_sub(MAX_ITEMS);
            for (id, group) in rows.into_iter().take(MAX_ITEMS) {
                let Some(c) = self.mailbox.contact(id) else { continue };
                if heading != Some(group) {
                    let name = group.and_then(|i| names.get(i as usize)).map_or_else(|| labels.no_category.clone(), |n| capped(n, MAX_FIELD));
                    blocks.push(spaced(Block::new(BlockKind::Heading(2), vec![text(name)]), if heading.is_none() { 0 } else { 3 }));
                    heading = Some(group);
                }
                blocks.extend(contact_blocks(self, c, labels, false));
            }
            if more > 0 {
                blocks.push(para(vec![muted(format!("+{more}"))]));
            }
        } else {
            for (n, c) in contacts.iter().enumerate() {
                blocks.extend(contact_blocks(self, c, labels, n == 0));
            }
        }
        Ok(Doc { title: labels.contacts.clone(), fields: Vec::new(), blocks, pictures: Default::default() })
    }

    /// The tasks `ids`, or those the Tasks list shows, as a document.
    pub fn print_tasks(&self, ids: &[Id], labels: &Labels) -> Result<Doc, CmdError> {
        let listed = ids.is_empty();
        let ids: Vec<Id> = if listed { crate::cmd::tasks::sorted(self, self.view.task_filter) } else { ids.to_vec() };
        if ids.is_empty() {
            return Err(fail("there are no tasks to print"));
        }
        if ids.len() > MAX_ITEMS {
            return Err(failed!("print at most {n} tasks at a time", n = MAX_ITEMS));
        }
        for id in &ids {
            self.mailbox.task(*id).ok_or_else(|| failed!("no task with id {id}", id = *id))?;
        }
        // Arranged by categories, the list puts each under each of its categories: so does the print.
        let mut more = 0;
        let groups: Vec<(Id, Option<Option<String>>)> = if listed && self.view.task_sort == crate::TaskSort::Categories {
            let tasks = ids.iter().filter_map(|id| self.mailbox.task(*id));
            let (rows, names) = crate::list::items_by_category(self, tasks.map(|t| (t.id, t.origin.account, t.categories.as_slice())));
            // One under each of its categories: past the cap the print says how many more there are.
            more = rows.len().saturating_sub(MAX_ITEMS);
            rows.into_iter().take(MAX_ITEMS).map(|(id, g)| (id, Some(g.and_then(|i| names.get(i as usize).cloned())))).collect()
        } else {
            ids.iter().map(|id| (*id, None)).collect()
        };
        let lang = self.dated();
        let head = [&labels.subject, &labels.due, &labels.status, &labels.importance, &labels.categories];
        let shares = [40u8, 14, 18, 12, 16];
        let mut rows = vec![Row {
            cells: head.iter().zip(shares).map(|(l, p)| Cell { width: Some(mailcraft_html::Length::Percent(p)), ..header_cell(l) }).collect(),
        }];
        let mut heading: Option<Option<String>> = None;
        for (id, group) in &groups {
            let Some(t) = self.mailbox.task(*id) else { continue };
            let t: &Task = t;
            if let Some(group) = group
                && heading.as_ref() != Some(group)
            {
                let name = group.as_deref().map_or_else(|| labels.no_category.clone(), |n| capped(n, MAX_FIELD));
                let mut c = header_cell(&name);
                c.colspan = 5;
                rows.push(Row { cells: vec![c] });
                heading = Some(group.clone());
            }
            let mut subject = vec![para(vec![text(capped(&t.title, MAX_FIELD))])];
            let notes = t.notes.trim();
            if !notes.is_empty() {
                let short: String = notes.chars().take(300).collect();
                subject.push(para(vec![small(muted(short))]));
            }
            let due = t.due.map(|d| date::medium(&lang, day_of(d))).unwrap_or_default();
            let status = match t.completed {
                Some(at) => format!("{} {}", labels.completed, date::medium(&lang, day_of(self.local(at).date))),
                None => labels.not_completed.clone(),
            };
            let importance = match t.importance {
                Importance::High => labels.high.clone(),
                Importance::Low => labels.low.clone(),
                Importance::Normal => labels.normal.clone(),
            };
            rows.push(Row {
                cells: vec![
                    cell(subject),
                    cell(vec![para(vec![text(due)])]),
                    cell(vec![para(vec![text(status)])]),
                    cell(vec![para(vec![text(importance)])]),
                    cell(vec![para(vec![text(capped(&t.categories.join(", "), MAX_FIELD))])]),
                ],
            });
        }
        let mut blocks = vec![table(rows, 5, true)];
        if more > 0 {
            blocks.push(para(vec![muted(format!("+{more}"))]));
        }
        Ok(Doc { title: labels.tasks.clone(), fields: Vec::new(), blocks, pictures: Default::default() })
    }
}

/// One contact: its name as a heading, then what is known of it, a line each.
fn contact_blocks(s: &Session, c: &Contact, labels: &Labels, first: bool) -> Vec<Block> {
    // (Its name as names are shown, #454.)
    let mut out = vec![spaced(Block::new(BlockKind::Heading(3), vec![text(c.shown_name(MAX_FIELD))]), if first { 0 } else { 2 })];
    let work: Vec<&str> =
        [c.title.as_str(), c.department.as_str(), c.company.as_str()].into_iter().map(str::trim).filter(|t| !t.is_empty()).collect();
    if !work.is_empty() {
        out.push(para(vec![muted(capped(&work.join(", "), MAX_FIELD))]));
    }
    let line = |label: &str, value: &str| -> Block {
        let label = if label.trim().is_empty() { String::new() } else { format!("{}: ", capped(label, 80)) };
        para(vec![muted(label), text(capped(value, MAX_FIELD))])
    };
    for e in c.emails.iter().filter(|e| !e.value.trim().is_empty()).take(MAX_LINES) {
        out.push(line(if e.label.is_empty() { &labels.email } else { &e.label }, &e.value));
    }
    for p in c.phones.iter().filter(|p| !p.value.trim().is_empty()).take(MAX_LINES) {
        out.push(line(if p.label.is_empty() { &labels.phone } else { &p.label }, &p.value));
    }
    for a in c.addresses.iter().take(MAX_LINES) {
        let place = [a.postal_code.trim(), a.city.trim()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
        let parts: Vec<&str> = [a.street.trim(), place.as_str(), a.region.trim(), a.country.trim()].into_iter().filter(|t| !t.is_empty()).collect();
        if !parts.is_empty() {
            out.push(line(if a.label.is_empty() { &labels.address } else { &a.label }, &parts.join(", ")));
        }
    }
    for w in c.websites.iter().filter(|w| !w.trim().is_empty()).take(MAX_LINES) {
        out.push(para(vec![text(capped(w, MAX_FIELD))]));
    }
    if let Some(b) = c.birthday {
        out.push(line(&labels.birthday, &date::long_without_weekday(&s.dated(), day_of(b))));
    }
    let notes = c.notes.trim();
    if !notes.is_empty() {
        out.push(para(vec![muted(format!("{}: ", capped(&labels.notes, 80))), text(capped(notes, MAX_NOTES))]));
    }
    out
}

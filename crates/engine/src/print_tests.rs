// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::json;

use crate::Session;
use crate::cmd::base64_decode;
use crate::print::{Labels, Request};

fn sample() -> Session {
    Session::new(crate::sample::mailbox(1_791_993_600, 0))
}

fn titled(s: &Session, subject: &str) -> u64 {
    s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap()
}

fn pdf_of(r: &serde_json::Value) -> Vec<u8> {
    base64_decode(r["data"].as_str().unwrap()).unwrap()
}

#[test]
fn save_as_pdf_prints_the_selected_message() {
    let mut s = sample();
    let id = titled(&s, "Your October invoice is ready");
    s.sel.messages = vec![id];
    let r = s.run("file.saveAsPdf", &json!({})).unwrap();
    assert_eq!(r["name"], "Your October invoice is ready.pdf");
    assert_eq!(r["pages"], 1);
    assert!(pdf_of(&r).starts_with(b"%PDF-"));
}

#[test]
fn print_takes_the_messages_named_each_on_its_own_page() {
    let mut s = sample();
    let ids = [titled(&s, "Welcome to the Atlas project"), titled(&s, "Lunch next week?")];
    let r = s.run("file.print", &json!({"ids": ids})).unwrap();
    assert_eq!(r["messages"], 2);
    assert_eq!(r["pages"], 2);
    let docs = s.print_docs(&Request { ids: ids.to_vec(), ..Request::default() }).unwrap();
    assert_eq!(docs[0].title, "Welcome to the Atlas project");
    assert_eq!(docs[0].fields[0].0, "From:");
    assert!(docs[0].fields.iter().any(|(label, value)| label == "Sent:" && value.contains("2026")), "{:?}", docs[0].fields);
}

#[test]
fn the_window_s_labels_and_paper_are_used() {
    let mut s = sample();
    let id = titled(&s, "Lunch next week?");
    let labels = json!({"from": "Von:", "sent": "Gesendet:", "to": "An:", "page": "Seite {n} von {m}"});
    let docs = s.print_docs(&Request { ids: vec![id], labels: Labels::from_params(Some(&labels)), ..Request::default() }).unwrap();
    assert_eq!(docs[0].fields[0].0, "Von:");
    let r = s.run("file.saveAsPdf", &json!({"id": id, "paper": "letter", "labels": labels})).unwrap();
    let text = String::from_utf8_lossy(&pdf_of(&r)).into_owned();
    assert!(text.contains("/MediaBox [0 0 612 792]"));
    assert!(s.run("file.saveAsPdf", &json!({"id": id, "paper": "a3"})).is_err());
}

#[test]
fn nothing_selected_or_too_much_is_said() {
    let mut s = sample();
    s.sel.messages.clear();
    s.sel.focus_row = None;
    assert!(s.run("file.print", &json!({})).is_err());
    assert!(s.run("file.print", &json!({"ids": [999_999]})).is_err());
    let many: Vec<u64> = (0..101).map(|_| titled(&s, "Lunch next week?")).collect();
    assert!(s.run("file.print", &json!({"ids": many})).is_err());
}

#[test]
fn printing_changes_nothing() {
    let mut s = sample();
    let id = titled(&s, "Lunch next week?");
    let before = serde_json::to_string(&s.mailbox).unwrap();
    s.run("file.print", &json!({"id": id})).unwrap();
    assert_eq!(serde_json::to_string(&s.mailbox).unwrap(), before);
}

fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image_png(&mut out);
    out.into_inner()
}

fn image_png(out: &mut std::io::Cursor<Vec<u8>>) {
    use std::io::Write;
    // A real PNG is not needed: the engine takes a picture by what its bytes start with, and the
    // print crate decodes it.
    out.write_all(b"\x89PNG\r\n\x1a\n").unwrap();
    out.write_all(&[7u8; 4096]).unwrap();
}

fn with_pictures(s: &mut Session, html: String, parts: Vec<mailcraft_model::Attachment>) -> u64 {
    let inbox = s.mailbox.inbox().unwrap();
    let mut m = mailcraft_model::Message { folder: inbox, subject: "Pictures".into(), ..Default::default() };
    m.body.html = Some(html);
    m.attachments = parts;
    s.mailbox.add_message(m).unwrap()
}

#[test]
fn a_picture_is_taken_once_however_its_address_is_spelled() {
    let mut s = sample();
    let html = r#"<img src="cid:abc@x"><img src="cid:ABC@X"><img src="cid:%61bc@x"><img src="cid:<abc@x>">"#.repeat(500);
    let logo =
        mailcraft_model::Attachment { content_id: "abc@x".into(), inline: true, ..mailcraft_model::Attachment::new("logo.png", "image/png", png()) };
    let id = with_pictures(&mut s, html, vec![logo]);
    let docs = s.print_docs(&Request { ids: vec![id], ..Request::default() }).unwrap();
    let pictures: Vec<_> = docs[0].pictures.values().collect();
    assert_eq!(pictures.len(), 4, "every spelling that names it");
    assert!(pictures.windows(2).all(|w| std::sync::Arc::ptr_eq(w[0], w[1])), "one copy of its bytes");
}

#[test]
fn only_pictures_within_the_caps_are_taken() {
    let mut s = sample();
    let big = mailcraft_model::Attachment {
        content_id: "big@x".into(),
        ..mailcraft_model::Attachment::new(
            "big.png",
            "image/png",
            [b"\x89PNG\r\n\x1a\n".to_vec(), vec![0; mailcraft_print::MAX_PICTURE_BYTES]].concat(),
        )
    };
    let file =
        mailcraft_model::Attachment { content_id: "file@x".into(), ..mailcraft_model::Attachment::new("a.zip", "application/zip", vec![1; 4096]) };
    let id = with_pictures(&mut s, r#"<img src="cid:big@x"><img src="cid:file@x">"#.into(), vec![big, file]);
    let docs = s.print_docs(&Request { ids: vec![id], ..Request::default() }).unwrap();
    assert!(docs[0].pictures.is_empty(), "too large, and no picture");
}

#[test]
fn a_message_not_downloaded_yet_is_refused_not_printed_from_its_preview() {
    let mut s = sample();
    let inbox = s.mailbox.inbox().unwrap();
    let server = mailcraft_model::sync::ServerMessage::default();
    let mut m = mailcraft_model::Message { folder: inbox, subject: "Later".into(), unfetched: true, server: Some(server), ..Default::default() };
    m.body.text = "Only the preview".into();
    let id = s.mailbox.add_message(m).unwrap();
    let e = s.run("file.saveAsPdf", &json!({"id": id})).unwrap_err().to_string();
    assert!(e.contains("isn't on this computer yet"), "{e}");
}

#[test]
fn the_system_s_faces_are_used_unless_the_host_names_others() {
    let mut s = sample();
    s.print_fallbacks = Some(Vec::new());
    assert!(s.print_fonts().unwrap().fallbacks.is_empty());
    s.print_fallbacks = None;
    let system = s.print_fonts().unwrap().fallbacks.len();
    assert!(system <= crate::system_fonts::fallback_paths().len());
    // A group whose first file isn't a face it prints with takes the next file of the group.
    let junk = std::env::temp_dir().join(format!("mailcraft-print-not-a-font-{}.ttf", std::process::id()));
    std::fs::write(&junk, b"not a font").unwrap();
    let inter = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/Inter-Regular.ttf");
    assert_eq!(crate::print::fallback_faces(&[vec![junk.clone(), inter.clone()]]).len(), 1);
    assert_eq!(crate::print::fallback_faces(&[vec![junk.clone()]]).len(), 0);
    assert_eq!(crate::print::fallback_faces(&[vec![inter.clone()], vec![inter]]).len(), 1, "one file, once");
    let _ = std::fs::remove_file(junk);
}

#[test]
fn a_print_of_several_messages_waits_for_each_one_not_downloaded() {
    let mut s = sample();
    let here = titled(&s, "Lunch next week?");
    let inbox = s.mailbox.inbox().unwrap();
    let mut later = |subject: &str| {
        let server = mailcraft_model::sync::ServerMessage { id: format!("M-{subject}"), ..Default::default() };
        let m = mailcraft_model::Message { folder: inbox, subject: subject.into(), unfetched: true, server: Some(server), ..Default::default() };
        s.mailbox.add_message(m).unwrap()
    };
    let (a, b) = (later("Later A"), later("Later B"));
    s.sel.messages = vec![here, a, b];
    let plan = s.fetch_first_plan("file.print", &json!({})).unwrap().expect("it waits for its messages");
    assert_eq!(plan.messages, [a, b]);
    // An agent's print of one message fetches that one, whatever else is selected.
    s.sel.messages = vec![a];
    let plan = s.fetch_first_plan("file.saveAsPdf", &json!({"ids": [b]})).unwrap().unwrap();
    assert_eq!(plan.messages, [b]);
    assert!(s.fetch_first_plan("file.print", &json!({"ids": [here]})).unwrap().is_none(), "nothing to wait for");
}

#[test]
fn the_header_lists_the_files_the_reading_pane_lists() {
    let mut s = sample();
    // Marked inline by its sender, but no <img> asks for it: listed, as in the reading pane; the
    // picture the body shows in place is not.
    let marked = mailcraft_model::Attachment { inline: true, ..mailcraft_model::Attachment::new("report.pdf", "application/pdf", vec![1; 64]) };
    let shown =
        mailcraft_model::Attachment { content_id: "abc@x".into(), inline: true, ..mailcraft_model::Attachment::new("logo.png", "image/png", png()) };
    let id = with_pictures(&mut s, r#"<img src="cid:abc@x">"#.into(), vec![marked, shown]);
    let docs = s.print_docs(&Request { ids: vec![id], ..Request::default() }).unwrap();
    let files = docs[0].fields.iter().find(|(label, _)| label == "Attachments:").map(|(_, v)| v.as_str());
    assert_eq!(files, Some("report.pdf"));
}

#[test]
fn a_print_that_stops_at_the_last_page_says_so() {
    let mut s = sample();
    let id = with_pictures(&mut s, format!("<pre>{}</pre>", "a line\n".repeat(mailcraft_print::MAX_PAGES * 70)), Vec::new());
    let r = s.run("file.saveAsPdf", &json!({"id": id})).unwrap();
    assert_eq!(r["pages"], mailcraft_print::MAX_PAGES);
    assert_eq!(r["truncated"], true);
    assert_eq!(r["maxPages"], mailcraft_print::MAX_PAGES);
    let r = s.run("file.print", &json!({"id": id})).unwrap();
    assert_eq!(r["truncated"], true);
    // A print that fits says nothing of it.
    let small = titled(&s, "Lunch next week?");
    let r = s.run("file.print", &json!({"id": small})).unwrap();
    assert!(r.get("truncated").is_none());
}

#[test]
fn the_body_printed_is_the_one_the_reading_pane_shows() {
    let mut s = sample();
    let body = |s: &mut Session, html: &str| {
        let inbox = s.mailbox.inbox().unwrap();
        let mut m = mailcraft_model::Message { folder: inbox, subject: "Two bodies".into(), ..Default::default() };
        m.body.html = Some(html.into());
        m.body.text = "Words only the text part says".into();
        let id = s.mailbox.add_message(m).unwrap();
        let docs = s.print_docs(&Request { ids: vec![id], ..Request::default() }).unwrap();
        format!("{:?}", docs[0].blocks)
    };
    // HTML that reads to text: the text part beside it is never printed.
    assert!(!body(&mut s, "<p>What the pane shows</p>").contains("text part says"));
    // HTML of nothing at all: the text part is.
    assert!(body(&mut s, "<div></div>").contains("text part says"));
    // Only a picture on the web, which the desktop pane offers to download: the HTML, as the pane.
    let remote = body(&mut s, r#"<img src="https://pictures.example/a.png" alt="A chart" width="40" height="40">"#);
    assert_eq!(remote.contains("text part says"), !mailcraft_model::shown::CAN_DOWNLOAD);
}

fn page_text(s: &Session, request: &Request) -> String {
    let docs = s.print_docs(request).unwrap();
    mailcraft_print::page_text(&docs, &s.print_fonts().unwrap(), &mailcraft_print::Options::default()).unwrap().join("\n")
}

fn calendar(from: &str, to: &str, style: crate::print_views::CalendarStyle) -> Request {
    Request {
        what: crate::print::What::Calendar {
            from: mailcraft_time::Date::parse_iso(from),
            to: mailcraft_time::Date::parse_iso(to),
            style: Some(style),
        },
        ..Request::default()
    }
}

#[test]
fn the_calendar_prints_as_a_month_or_day_by_day() {
    use crate::print_views::CalendarStyle;
    let s = sample();
    let month = page_text(&s, &calendar("2026-10-01", "2026-10-31", CalendarStyle::Month));
    assert!(month.contains("October 2026") && month.contains("Team") && month.contains("Budget"), "{month}");
    let days = page_text(&s, &calendar("2026-10-12", "2026-10-16", CalendarStyle::Agenda));
    for want in ["Monday, October 12, 2026", "9:30 AM – 9:45 AM", "Budget sync", "Room Oak", "Friday, October 16, 2026"] {
        assert!(days.contains(want), "{want:?} missing from:\n{days}");
    }
    assert!(days.find("Monday").unwrap() < days.find("Friday").unwrap());
    let empty = page_text(&s, &calendar("2031-03-01", "2031-03-01", CalendarStyle::Agenda));
    assert!(empty.contains("Nothing planned"), "{empty}");
}

/// #2832: the printed month's columns begin with the first day of the week, whichever it is.
#[test]
fn a_printed_month_begins_its_weeks_on_the_chosen_day() {
    let mut s = sample();
    let names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    for (i, name) in names.iter().enumerate() {
        s.run("file.options", &json!({"weekStart": name})).unwrap();
        let text = page_text(&s, &calendar("2031-03-01", "2031-03-31", crate::print_views::CalendarStyle::Month));
        let heads: String = names.iter().cycle().skip(i).take(7).copied().collect();
        assert!(text.lines().any(|line| line == heads), "{heads} in {text}");
    }
}

#[test]
fn contacts_and_tasks_print_what_their_lists_show() {
    let mut s = sample();
    let contacts = page_text(&s, &Request { what: crate::print::What::Contacts, ..Request::default() });
    assert!(contacts.contains("Contacts") && contacts.contains("Priya Nair") && contacts.contains("priya@lumen.example"), "{contacts}");
    let tasks = page_text(&s, &Request { what: crate::print::What::Tasks, ..Request::default() });
    for want in ["Tasks", "Subject", "Due", "Importance", "Not completed", "High"] {
        assert!(tasks.contains(want), "{want:?} missing from:\n{tasks}");
    }
    s.view.module = crate::Module::Tasks;
    let r = s.run("file.saveAsPdf", &json!({})).unwrap();
    assert_eq!(r["name"], "Tasks.pdf");
}

#[test]
fn printing_the_module_in_view_and_what_is_refused() {
    let mut s = sample();
    s.view.module = crate::Module::Calendar;
    let r = s.run("file.print", &json!({"labels": {"calendar": "Kalender"}})).unwrap();
    assert_eq!(r["name"], "Kalender.pdf");
    assert!(s.run("file.print", &json!({"what": "notes"})).is_err());
    assert!(s.run("file.print", &json!({"what": "calendar", "style": "year"})).is_err());
    assert!(s.run("file.print", &json!({"what": "calendar", "from": "2026-01-01", "to": "2028-01-01"})).is_err());
    assert!(s.run("file.print", &json!({"what": "calendar", "from": "2026-02-01", "to": "2026-01-01"})).is_err());
    assert!(s.run("file.print", &json!({"what": "contacts", "ids": [999_999]})).is_err());
}

#[test]
fn the_month_in_view_prints_that_month_alone() {
    let mut s = sample();
    s.view.module = crate::Module::Calendar;
    s.view.calendar = crate::CalView::Month;
    s.view.date = mailcraft_time::Date::parse_iso("2026-10-14").unwrap();
    let text = page_text(&s, &Request { what: crate::print::What::Calendar { from: None, to: None, style: None }, ..Request::default() });
    assert!(text.contains("October 2026"), "{text}");
    assert!(!text.contains("September 2026"), "a grid of its own for the days before: {text}");
}

#[test]
fn a_month_view_of_chosen_weeks_prints_those_weeks() {
    let mut s = sample();
    s.view.module = crate::Module::Calendar;
    s.view.calendar = crate::CalView::Month;
    s.view.date = mailcraft_time::Date::parse_iso("2026-01-26").unwrap();
    s.view.weeks = 3;
    let (from, to) = crate::cmd::view::calendar_range(&s);
    assert_eq!(to.month, 2, "the weeks run into February: {from:?} {to:?}");
    let docs = s.print_docs(&Request { what: crate::print::What::Calendar { from: None, to: None, style: None }, ..Request::default() }).unwrap();
    let text = page_text(&s, &Request { what: crate::print::What::Calendar { from: None, to: None, style: None }, ..Request::default() });
    assert!(text.contains("January 2026") && text.contains("February 2026"), "{text}");
    let said = &docs[0].fields[0].1;
    assert!(said.contains("January") && said.contains("February"), "{said}");
}

#[test]
fn an_item_over_several_days_is_in_each_of_them_in_the_month() {
    let mut s = sample();
    s.run("calendar.new", &json!({"title": "Holiday week", "start": "2026-09-28", "end": "2026-10-04", "allDay": true})).unwrap();
    let text = page_text(&s, &calendar("2026-10-01", "2026-10-31", crate::print_views::CalendarStyle::Month));
    assert!(text.matches("Holiday week").count() >= 3, "{text}");
}

#[test]
fn ids_name_messages_whatever_is_in_view() {
    let mut s = sample();
    let id = titled(&s, "Lunch next week?");
    s.view.module = crate::Module::Calendar;
    let r = s.run("file.saveAsPdf", &json!({"id": id})).unwrap();
    assert_eq!(r["name"], "Lunch next week_.pdf");
    let e = s.run("file.print", &json!({"what": "contacts", "ids": [0]})).unwrap_err().to_string();
    assert!(e.contains("contact ids"), "{e}");
    assert!(s.run("file.print", &json!({"what": "calendar", "id": id})).is_err());
}

#[test]
fn tasks_arranged_by_categories_print_under_their_categories() {
    let mut s = sample();
    s.view.task_filter = crate::TaskFilter::All;
    s.view.task_sort = crate::TaskSort::Categories;
    let text = page_text(&s, &Request { what: crate::print::What::Tasks, ..Request::default() });
    assert!(text.contains("No category") || s.mailbox.tasks.values().all(|t| !t.categories.is_empty()), "{text}");
    for c in s.mailbox.tasks.values().flat_map(|t| t.categories.clone()) {
        assert!(text.contains(&c), "{c} missing: {text}");
    }
}

/// The rows of the tables in `doc`, and the text of its paragraphs.
fn rows_and_text(doc: &mailcraft_print::Doc) -> (usize, String) {
    let mut rows = 0;
    let mut text = String::new();
    for b in &doc.blocks {
        match &b.kind {
            mailcraft_html::BlockKind::Table(t) => rows += t.rows.len(),
            _ => b.spans.iter().for_each(|s| text.push_str(&s.text)),
        }
    }
    (rows, text)
}

#[test]
fn a_crowded_day_by_day_print_stops_writing_appointments_at_its_cap() {
    let mut s = sample();
    let day = mailcraft_time::Date::parse_iso("2031-03-03").unwrap();
    let template = s.mailbox.events.values().find(|e| !e.all_day && e.recurrence.is_none()).map(|e| (**e).clone()).unwrap();
    let start = mailcraft_time::DateTime { date: day, ..template.start };
    let end = mailcraft_time::DateTime { date: day, ..template.end };
    for _ in 0..5_010 {
        s.mailbox.add_event(mailcraft_model::Event { id: 0, start, end, ..template.clone() }).unwrap();
    }
    let doc = s.print_calendar(day, day, crate::print_views::CalendarStyle::Agenda, &Labels::default()).unwrap();
    let (rows, text) = rows_and_text(&doc);
    assert_eq!(rows, 5_000);
    let more = crate::cmd::calendar::occurrences(&s, day, day).len() - 5_000;
    assert!(more >= 10 && text.ends_with(&format!("+{more}")), "{text}");
}

#[test]
fn a_contact_with_endless_addresses_prints_the_first_of_them() {
    let mut s = sample();
    let mut c = s.mailbox.contacts.values().next().map(|c| (**c).clone()).unwrap();
    c.id = 0;
    c.emails = (0..10_000).map(|n| mailcraft_model::Labeled::new("", format!("a{n}@example.org"))).collect();
    let id = s.mailbox.add_contact(c);
    let doc = s.print_contacts(&[id], &Labels::default()).unwrap();
    let emails = doc.blocks.iter().filter(|b| b.spans.iter().any(|sp| sp.text.contains("@example.org"))).count();
    assert_eq!(emails, 50);
}

#[test]
fn an_overnight_appointment_is_on_the_day_it_ends_but_not_one_ending_at_midnight() {
    let mut s = sample();
    s.run("calendar.new", &json!({"title": "Night shift", "start": "2031-03-03T23:00", "end": "2031-03-04T01:00"})).unwrap();
    s.run("calendar.new", &json!({"title": "Late film", "start": "2031-03-05T21:00", "end": "2031-03-06T00:00"})).unwrap();
    let text = page_text(&s, &calendar("2031-03-03", "2031-03-06", crate::print_views::CalendarStyle::Agenda));
    assert_eq!(text.matches("Night shift").count(), 2, "{text}");
    assert_eq!(text.matches("Late film").count(), 1, "{text}");
}

#[test]
fn tasks_past_the_cap_under_their_categories_are_counted_not_dropped() {
    let mut s = sample();
    s.view.task_filter = crate::TaskFilter::All;
    s.view.task_sort = crate::TaskSort::Categories;
    let mut t = s.mailbox.tasks.values().next().map(|t| (**t).clone()).unwrap();
    t.categories = vec!["A".into(), "B".into()];
    t.completed = None;
    for _ in 0..2_600 {
        t.id = 0;
        s.mailbox.add_task(t.clone());
    }
    let listed = crate::cmd::tasks::sorted(&s, s.view.task_filter).len();
    assert!(listed <= crate::print_views::MAX_ITEMS, "{listed}");
    let doc = s.print_tasks(&[], &Labels::default()).unwrap();
    let (_, text) = rows_and_text(&doc);
    assert!(text.starts_with('+'), "the rows past the cap are counted: {text:?}");
}

#[test]
fn a_month_fills_the_shaded_days_of_the_months_either_side() {
    use crate::print_views::CalendarStyle;
    let mut s = sample();
    // September 2026 runs Tuesday to Wednesday: its grid shows 31 August and 1–3 October whichever
    // day the week starts on.
    s.run("calendar.new", &json!({"title": "Leading item", "start": "2026-08-31T10:00", "end": "2026-08-31T11:00"})).unwrap();
    s.run("calendar.new", &json!({"title": "Trailing item", "start": "2026-10-02T10:00", "end": "2026-10-02T11:00"})).unwrap();
    for n in 0..11 {
        s.run("calendar.new", &json!({"title": format!("Crowd {n:02}"), "start": "2026-10-01T09:00", "end": "2026-10-01T09:30"})).unwrap();
    }
    let request = calendar("2026-09-01", "2026-09-30", CalendarStyle::Month);
    let text = page_text(&s, &request);
    assert!(text.contains("Leading item") && text.contains("Trailing item"), "{text}");
    // The cap of a day holds on a shaded day too: eight, then how many more.
    let oct1 = mailcraft_time::Date::parse_iso("2026-10-01").unwrap();
    let that_day = crate::cmd::calendar::occurrences(&s, oct1, oct1).len();
    assert!(that_day >= 11 && text.matches("Crowd").count() <= 8, "{text}");
    assert!(text.contains(&format!("+{}", that_day - 8)), "{text}");
    // The days either side are still shaded.
    let docs = s.print_docs(&request).unwrap();
    let cells: Vec<_> = docs[0]
        .blocks
        .iter()
        .filter_map(|b| if let mailcraft_html::BlockKind::Table(t) = &b.kind { Some(t) } else { None })
        .flat_map(|t| t.rows.iter().flat_map(|r| r.cells.iter()))
        .collect();
    for title in ["Leading item", "Trailing item"] {
        let cell = cells.iter().find(|c| format!("{:?}", c.blocks).contains(title)).unwrap();
        assert!(cell.background.is_some(), "{title} is on a day of another month");
    }
    // Asked for a few days, the rest of the month around them is read too.
    let text = page_text(&s, &calendar("2026-09-10", "2026-09-12", CalendarStyle::Month));
    assert!(text.contains("Leading item") && text.contains("Trailing item"), "{text}");
}

/// A one-pixel PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

#[test]
fn web_pictures_print_only_as_the_reading_pane_has_them() {
    let mut s = sample();
    let inbox = s.mailbox.inbox().unwrap();
    let mut m = mailcraft_model::Message { folder: inbox, subject: "Only pictures".into(), ..Default::default() };
    m.body.html = Some(
        r#"<table><tr><td><img src="https://pictures.example/a.png" alt="Spring sale" width="40" height="40"></td></tr></table>
           <img src="https://pictures.example/b.png" alt="Shop now" width="40" height="40">"#
            .into(),
    );
    let id = s.mailbox.add_message(m).unwrap();
    // Nothing fetched for the print: one plain line says so, never every picture's alt text (#2264).
    let text = page_text(&s, &Request { ids: vec![id], ..Request::default() });
    assert!(text.contains("Pictures from the web weren't printed."), "{text}");
    assert!(!text.contains("Spring sale") && !text.contains("Shop now"), "{text}");
    // Those the window already has for a message whose pictures the owner let show print; the
    // rest is said in the line.
    let mut request = Request { ids: vec![id], pictures_shown: vec![id], ..Request::default() };
    request.web_pictures.insert("https://pictures.example/a.png".into(), std::sync::Arc::new(PNG.to_vec()));
    let docs = s.print_docs(&request).unwrap();
    assert!(docs[0].pictures.contains_key("https://pictures.example/a.png"));
    let text = page_text(&s, &request);
    assert!(text.contains("Pictures from the web weren't printed.") && !text.contains("Shop now"), "{text}");
    // All of them here: no line.
    request.web_pictures.insert("https://pictures.example/b.png".into(), std::sync::Arc::new(PNG.to_vec()));
    assert!(!page_text(&s, &request).contains("weren't printed"));
    // Bytes that turn out not to be a picture are left out with the others, in the one line.
    request.web_pictures.insert("https://pictures.example/b.png".into(), std::sync::Arc::new(vec![1, 2, 3]));
    let text = page_text(&s, &request);
    assert!(text.contains("weren't printed") && !text.contains("Shop now"), "{text}");
    // Bytes the window has, for a message whose pictures were never let show, aren't used.
    request.pictures_shown.clear();
    assert!(s.print_docs(&request).unwrap()[0].pictures.is_empty());
}

#[test]
fn web_pictures_past_the_most_looked_up_are_left_out_too() {
    let mut s = sample();
    let inbox = s.mailbox.inbox().unwrap();
    let mut m = mailcraft_model::Message { folder: inbox, subject: "Many pictures".into(), ..Default::default() };
    let n = crate::print::MAX_PICTURE_ADDRESSES + 5;
    m.body.html = Some((0..n).map(|i| format!(r#"<img src="https://pictures.example/{i}.png" alt="Alt{i}" width="40" height="40">"#)).collect());
    let id = s.mailbox.add_message(m).unwrap();
    let docs = s.print_docs(&Request { ids: vec![id], ..Request::default() }).unwrap();
    assert!(mailcraft_html::images(&docs[0].blocks).is_empty(), "every picture from the web is left out");
    assert!(format!("{:?}", docs[0].blocks).contains("weren't printed"));
}

/// An S/MIME Encrypted message as it came (#2423).
fn encrypted(s: &mut Session) -> u64 {
    let bytes = b"From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: Vault\r\nMIME-Version: 1.0\r\nContent-Type: application/pkcs7-mime; smime-type=enveloped-data; name=smime.p7m\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=smime.p7m\r\n\r\nMA8GCSqGSIb3DQEHA6ACMAA=\r\n";
    let mut m = mailcraft_mime_model::parse_fetched(bytes);
    m.folder = s.mailbox.inbox().unwrap();
    s.mailbox.add_message(m).unwrap()
}

/// #2423: an Encrypted message, opened or not, is never printed as its stored envelope with
/// nothing said, and what it opened to is never printed or written out: the print is refused,
/// saying why, by the command and the window alike.
#[test]
fn an_encrypted_message_is_refused_not_printed_as_its_envelope() {
    let mut s = sample();
    s.clock.now = Some(1_794_182_400);
    let id = encrypted(&mut s);
    let other = titled(&s, "Lunch next week?");
    let refused = |s: &mut Session| {
        for cmd in ["file.saveAsPdf", "file.print"] {
            for params in [json!({"id": id}), json!({"ids": [other, id]})] {
                let e = s.run(cmd, &params).unwrap_err().to_string();
                assert!(e.contains("Vault") && e.contains("Encrypted"), "{cmd}: {e}");
            }
        }
        let window = Request { ids: vec![id], ..Default::default() };
        assert!(s.print_prepare(&window).is_err());
    };
    refused(&mut s);
    let job = s.begin_decrypt(id).expect("a job");
    let plain = crate::decrypt::Plain {
        data: zeroize::Zeroizing::new(b"Content-Type: text/plain\r\n\r\nthe vault code is 4417\r\n".to_vec()),
        inline: false,
        signatures: Vec::new(),
        authenticated: true,
    };
    s.finish_decrypt(id, job.token, Ok(plain));
    assert!(s.decrypted_message(id).is_some());
    refused(&mut s);
    // One without the bytes it came as, which looks Encrypted, too.
    let bare = mailcraft_model::Message {
        folder: s.mailbox.inbox().unwrap(),
        subject: "Vault".into(),
        attachments: vec![mailcraft_model::Attachment { name: "smime.p7m".into(), mime: "application/pkcs7-mime".into(), ..Default::default() }],
        ..Default::default()
    };
    let bare = s.mailbox.add_message(bare).unwrap();
    let e = s.run("file.saveAsPdf", &json!({"id": bare})).unwrap_err().to_string();
    assert!(e.contains("Encrypted"), "{e}");
    // Any other message prints as before.
    assert!(s.run("file.saveAsPdf", &json!({"id": other})).is_ok());
}

/// Runs `f` on a thread of its own and fails if it does not finish within a few seconds.
fn finishes_quickly(f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    assert!(rx.recv_timeout(std::time::Duration::from_secs(20)).is_ok(), "the print never finished");
}

#[test]
fn the_last_weeks_the_calendar_has_print_and_stop() {
    // Six weeks from 9999-11-15 run into the calendar's last day, which cannot be stepped past.
    finishes_quickly(|| {
        let mut s = sample();
        s.view.module = crate::Module::Calendar;
        s.view.calendar = crate::CalView::Month;
        s.view.date = mailcraft_time::Date::parse_iso("9999-11-15").unwrap();
        s.view.weeks = 6;
        let text = page_text(&s, &Request { what: crate::print::What::Calendar { from: None, to: None, style: None }, ..Request::default() });
        assert!(text.contains("December 9999"), "{text}");
        // Day by day to the last day, and a month grid of only the last month.
        let last = mailcraft_time::Date::parse_iso("9999-12-31").unwrap();
        for (from, style) in [
            ("9999-12-01", crate::print_views::CalendarStyle::Agenda),
            ("9999-12-31", crate::print_views::CalendarStyle::Month),
            ("0001-01-01", crate::print_views::CalendarStyle::Month),
        ] {
            let from = mailcraft_time::Date::parse_iso(from).unwrap();
            let to = if from.year == 1 { from.end_of_month() } else { last };
            let what = crate::print::What::Calendar { from: Some(from), to: Some(to), style: Some(style) };
            s.print_docs(&Request { what, ..Request::default() }).unwrap();
        }
    });
}

#[test]
fn a_first_day_past_the_weeks_in_view_says_the_end_is_before_it() {
    let mut s = sample();
    s.view.module = crate::Module::Calendar;
    s.view.calendar = crate::CalView::Month;
    s.view.date = mailcraft_time::Date::parse_iso("2026-01-05").unwrap();
    s.view.weeks = 2;
    let from = mailcraft_time::Date::parse_iso("2026-01-25").unwrap();
    let what = crate::print::What::Calendar { from: Some(from), to: None, style: None };
    let Err(e) = s.print_docs(&Request { what, ..Request::default() }) else { panic!("printed days after their end") };
    assert!(e.to_string().contains("the end is before the start"), "{e}");
}

#[test]
fn a_block_first_after_a_picture_is_left_out_is_not_beside_anything() {
    let mut blocks = mailcraft_html::parse(r#"<img src="https://example.org/a.png"> Total 7"#);
    let gone: std::collections::HashSet<String> = ["https://example.org/a.png".to_string()].into();
    crate::print::without_pictures(&mut blocks, &gone);
    assert!(!blocks.is_empty() && blocks.iter().all(|b| !matches!(b.kind, mailcraft_html::BlockKind::Image { .. })));
    assert!(!blocks[0].beside);
}

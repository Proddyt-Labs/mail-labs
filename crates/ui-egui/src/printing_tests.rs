// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Print (#32): the dialog opens for the selection, sends the job the owner set up to the
//! printer they picked, and without a printer opens the PDF to be printed from the viewer.

use std::sync::{Arc, Mutex};

use egui::PointerButton;
use serde_json::json;

use crate::people_view::testing::{self, Window, text};
use crate::printing::{Host, Job, Printer, pages_in_range, printing_said, valid_range, with_labels};

/// A message of the sample mailbox.
const INVOICE: u64 = 15;

type Jobs = Arc<Mutex<Vec<Job>>>;

fn window(printers: bool) -> (Window, Jobs, Arc<Mutex<Vec<String>>>) {
    let mut h = testing::window("view.mail");
    let app = h.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    let jobs: Jobs = Default::default();
    if printers {
        let sink = jobs.clone();
        app.services.print = Some(Host {
            printers: std::sync::Arc::new(|| {
                vec![
                    Printer { name: "Office_Laser".into(), label: "Laser".into(), default: false },
                    Printer { name: "Home_Inkjet".into(), label: "Inkjet".into(), default: true },
                ]
            }),
            submit: std::sync::Arc::new(move |job| {
                sink.lock().unwrap().push(job);
                Ok(())
            }),
        });
    }
    let opened: Arc<Mutex<Vec<String>>> = Default::default();
    let sink = opened.clone();
    app.services.open_file = Some(Box::new(move |name, bytes| {
        assert!(bytes.starts_with(b"%PDF-"));
        sink.lock().unwrap().push(name.to_string());
        Ok(())
    }));
    app.run("mail.select", json!({"id": INVOICE})).unwrap();
    h.run_steps(3);
    (h, jobs, opened)
}

/// The frames it takes the dialog to lay the pages out and list the printers.
fn settle(h: &mut Window) {
    for _ in 0..3000 {
        h.run_steps(1);
        let busy = matches!(&h.state().dialog, Some(crate::dialogs::Dialog::Print(d)) if d.busy(h.state()));
        if !busy {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the Print dialog was still busy after the wait");
}

/// The job and the PDF are made off the window thread: run frames (bounded) until `done`.
fn until(h: &mut Window, done: impl Fn() -> bool) {
    for _ in 0..2000 {
        if done() {
            return;
        }
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("what the test waited for didn't happen in time");
}

/// Click the control `kind` where the window last drew it. The pause comes first (so the click
/// isn't one more of an earlier one's), and the place is read after it: a dialog that grows a
/// line meanwhile is centred again, and its controls move with it.
fn press(h: &mut Window, kind: &str) {
    h.run_steps(45);
    let pos = h.state().hit.rect_in(0, kind, 0).unwrap_or_else(|| panic!("no {kind}")).center();
    h.input_mut().events.push(egui::Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

#[test]
fn the_job_goes_to_the_default_printer_as_the_owner_set_it_up() {
    let (mut h, jobs, _) = window(true);
    h.state_mut().run("file.print", json!({})).unwrap();
    settle(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("print"));
    press(&mut h, "printSomePages");
    press(&mut h, "printRange");
    text(&mut h, "1");
    press(&mut h, "printTwoSided");
    press(&mut h, "printLetter");
    settle(&mut h);
    press(&mut h, "printGo");
    until(&mut h, || !jobs.lock().unwrap().is_empty());
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    let jobs = jobs.lock().unwrap();
    assert_eq!(jobs.len(), 1);
    let job = &jobs[0];
    assert_eq!(job.printer, "Home_Inkjet");
    assert_eq!(job.title, "Your October invoice is ready");
    assert_eq!((job.copies, job.pages.as_deref(), job.two_sided, job.color, job.paper), (1, Some("1"), true, true, "Letter"));
    assert!(job.pdf.starts_with(b"%PDF-") && String::from_utf8_lossy(&job.pdf).contains("/MediaBox [0 0 612 792]"));
    let said = h.state().status_msg.as_ref().map(|(s, _)| s.clone()).unwrap_or_default();
    assert!(said.contains("Inkjet"), "{said}");
}

#[test]
fn without_a_printer_the_pdf_opens_in_the_viewer() {
    let (mut h, _, opened) = window(false);
    h.state_mut().run("file.print", json!({})).unwrap();
    settle(&mut h);
    press(&mut h, "printGo");
    until(&mut h, || !opened.lock().unwrap().is_empty());
    assert_eq!(*opened.lock().unwrap(), ["Your October invoice is ready.pdf"]);
}

#[test]
fn nothing_selected_opens_no_dialog() {
    let (mut h, jobs, _) = window(true);
    h.state_mut().session.sel.messages.clear();
    let _ = h.state_mut().run("file.print", json!({}));
    h.run_steps(2);
    assert!(!matches!(h.state().dialog.as_ref().map(|d| d.name()), Some("print")));
    assert!(jobs.lock().unwrap().is_empty());
}

#[test]
fn page_ranges_and_labels() {
    for ok in ["1", "1-3", "1-3, 5", " 2 ,4-4 "] {
        assert!(valid_range(ok), "{ok}");
    }
    for bad in ["", "0", "3-1", "a", "1-", "-2", "1,,2", &"1,".repeat(40)] {
        assert!(!valid_range(bad), "{bad}");
    }
    let p = with_labels("file.saveAsPdf", json!({"id": 3}));
    assert_eq!(p["labels"]["from"], "From:");
    assert_eq!(p["id"], 3);
    assert_eq!(with_labels("file.saveAsPdf", json!({"labels": {"from": "Von:"}}))["labels"]["from"], "Von:");
    assert_eq!(with_labels("mail.flag", json!({"id": 3})), json!({"id": 3}));
}

#[test]
fn the_dialog_prints_what_it_counted_though_the_selection_moves_on() {
    let (mut h, jobs, _) = window(true);
    h.state_mut().run("file.print", json!({})).unwrap();
    settle(&mut h);
    let other = h.state().session.mailbox.messages.keys().copied().find(|id| *id != INVOICE).unwrap();
    h.state_mut().session.sel.messages = vec![other];
    let Some(crate::dialogs::Dialog::Print(d)) = &h.state().dialog else { panic!("no dialog") };
    assert_eq!(d.ids(), [INVOICE]);
    // The window draws the new selection first, so the button is clicked where it now is.
    settle(&mut h);
    h.run_steps(2);
    press(&mut h, "printGo");
    until(&mut h, || !jobs.lock().unwrap().is_empty());
    assert_eq!(jobs.lock().unwrap()[0].title, "Your October invoice is ready");
}

#[test]
fn a_printer_that_says_no_is_said_once_and_the_dialog_stays() {
    let (mut h, _, _) = window(true);
    if let Some(host) = h.state_mut().services.print.as_mut() {
        host.submit = Arc::new(|_| Err(crate::printing::PrintError::NoAnswer));
    }
    h.state_mut().run("file.print", json!({})).unwrap();
    settle(&mut h);
    press(&mut h, "printGo");
    settle(&mut h);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("print"));
}

#[test]
fn an_agent_s_print_comes_back_as_data_without_a_dialog() {
    let (mut h, _, _) = window(true);
    h.state_mut().session.agent = Some(Vec::new());
    let r = h.state_mut().execute("file.print", json!({})).unwrap();
    h.state_mut().session.agent = None;
    assert!(r["data"].as_str().is_some_and(|d| !d.is_empty()), "{r}");
    assert!(h.state().dialog.is_none());
}

#[test]
fn naming_messages_both_ways_opens_no_dialog() {
    let (mut h, jobs, _) = window(true);
    let id = h.state().session.sel.messages.first().copied().unwrap_or(1);
    let _ = h.state_mut().run("file.print", json!({"id": id, "ids": [id]}));
    h.run_steps(2);
    assert!(!matches!(h.state().dialog.as_ref().map(|d| d.name()), Some("print")));
    assert!(jobs.lock().unwrap().is_empty());
}

#[test]
fn the_dialog_stays_while_a_job_is_on_its_way() {
    let (mut h, _, _) = window(true);
    // A printer that answers when told to: the job is on its way until then.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    if let Some(host) = h.state_mut().services.print.as_mut() {
        host.submit = Arc::new(move |_| {
            let _ = held.lock().map(|rx| rx.recv());
            Ok(())
        });
    }
    h.state_mut().run("file.print", json!({})).unwrap();
    settle(&mut h);
    press(&mut h, "printGo");
    h.run_steps(3);
    let sending = |h: &Window| matches!(&h.state().dialog, Some(crate::dialogs::Dialog::Print(d)) if d.sending(h.state()));
    assert!(sending(&h), "the job is out");
    testing::key(&mut h, egui::Key::Escape);
    h.run_steps(3);
    assert!(sending(&h), "Escape leaves the dialog while the job is out");
    press(&mut h, "printCancel");
    h.run_steps(3);
    assert!(sending(&h), "Cancel leaves it too");
    assert!(h.state_mut().run("ui.closeDialog", json!({})).is_err(), "and so does ui.closeDialog");
    assert!(sending(&h));
    release.send(()).unwrap();
    for _ in 0..400 {
        if h.state().dialog.is_none() {
            break;
        }
        h.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(h.state().dialog.is_none(), "it closes once the job has reported back");
}

#[test]
fn the_calendar_prints_in_the_style_chosen() {
    use mailcraft_engine::print::{Request, What};
    use mailcraft_engine::print_views::CalendarStyle;
    let (mut h, jobs, _) = window(true);
    h.state_mut().run("view.calendar", json!({})).unwrap();
    h.run_steps(2);
    h.state_mut().run("file.print", json!({"what": "calendar", "style": "agenda"})).unwrap();
    settle(&mut h);
    assert!(h.state().hit.rect_in(0, "printMonth", 0).is_some(), "the calendar asks for its style");
    press(&mut h, "printMonth");
    settle(&mut h);
    press(&mut h, "printGo");
    settle(&mut h);
    let jobs = jobs.lock().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].title, "Calendar");
    // The pages sent are the month's, not the days' the dialog was opened with.
    let pdf = |style| {
        let request =
            Request { what: What::Calendar { from: None, to: None, style: Some(style) }, labels: crate::printing::labels(), ..Request::default() };
        h.state().session.print_pdf(&request).unwrap().0
    };
    assert_eq!(jobs[0].pdf, pdf(CalendarStyle::Month));
    assert_ne!(jobs[0].pdf, pdf(CalendarStyle::Agenda));
}

#[test]
fn the_dialog_keeps_the_days_and_the_style_it_was_asked_for() {
    let (mut h, _, _) = window(true);
    h.state_mut().run("file.print", json!({"what": "calendar", "from": "2026-10-12", "to": "2026-10-16", "style": "agenda"})).unwrap();
    settle(&mut h);
    let Some(crate::dialogs::Dialog::Print(d)) = &h.state().dialog else { panic!("no dialog") };
    assert_eq!(d.month(), Some(false));
    let what = d.request().what;
    let day = |s: &str| mailcraft_time::Date::parse_iso(s);
    assert_eq!(
        what,
        mailcraft_engine::print::What::Calendar {
            from: day("2026-10-12"),
            to: day("2026-10-16"),
            style: Some(mailcraft_engine::print_views::CalendarStyle::Agenda)
        }
    );
}

/// A printer that answers what `answer` says when the test lets it.
fn held_printer(h: &mut Window, answer: Result<(), crate::printing::PrintError>) -> std::sync::mpsc::Sender<()> {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    let answer = Mutex::new(Some(answer));
    if let Some(host) = h.state_mut().services.print.as_mut() {
        host.submit = Arc::new(move |_| {
            let _ = held.lock().map(|rx| rx.recv());
            answer.lock().ok().and_then(|mut a| a.take()).unwrap_or(Ok(()))
        });
    }
    release
}

fn status(h: &Window) -> String {
    h.state().status_msg.as_ref().map(|(s, _)| s.clone()).unwrap_or_default()
}

#[test]
fn a_dialog_opened_over_a_job_on_its_way_leaves_its_report_said() {
    for (answer, want) in
        [(Ok(()), "Printing 1 page on Inkjet".to_string()), (Err(crate::printing::PrintError::Refused), crate::printing::PrintError::Refused.said())]
    {
        let (mut h, _, _) = window(true);
        let release = held_printer(&mut h, answer);
        h.state_mut().run("file.print", json!({})).unwrap();
        settle(&mut h);
        press(&mut h, "printGo");
        h.run_steps(3);
        // Another dialog takes the Print dialog's place while the job is out (#2263).
        h.state_mut().dialog = Some(crate::dialogs::Dialog::Refused { text: "Not now".into() });
        h.run_steps(2);
        h.state_mut().status_msg = None;
        release.send(()).unwrap();
        for _ in 0..400 {
            if !status(&h).is_empty() {
                break;
            }
            h.run_steps(1);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(status(&h), want);
        assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("refused"), "the dialog on top stays");
    }
}

#[test]
fn the_web_pictures_a_message_shows_are_handed_to_the_print_and_none_is_fetched() {
    let (mut h, _, _) = window(true);
    let asked: Arc<Mutex<Vec<String>>> = Default::default();
    let app = h.state_mut();
    let sink = asked.clone();
    app.services.pictures = Some(Box::new(move |url: String, _keep: bool| {
        sink.lock().unwrap().push(url);
        std::sync::mpsc::channel().1
    }));
    let inbox = app.session.mailbox.inbox().unwrap();
    let mut m = mailcraft_model::Message { folder: inbox, subject: "Only pictures".into(), ..Default::default() };
    m.body.html = Some(r#"<img src="https://pictures.example/a.png" alt="Spring sale" width="40" height="40"><img src="https://pictures.example/b.png" alt="Shop now" width="40" height="40">"#.into());
    let id = app.session.mailbox.add_message(m).unwrap();
    let ctx = h.ctx.clone();
    crate::reading::images::Pictures::of(&ctx).lock().unwrap().set_remote(
        Arc::from("https://pictures.example/a.png"),
        crate::reading::images::Remote::Ready(Arc::new(vec![1, 2, 3])),
        0,
    );
    let request = |h: &mut Window| {
        h.state_mut().run("file.print", json!({"id": id})).unwrap();
        settle(h);
        let Some(crate::dialogs::Dialog::Print(d)) = h.state_mut().dialog.take() else { panic!("no dialog") };
        d.request().clone()
    };
    // Pictures the owner hasn't let show: nothing of the window's is handed over.
    let r = request(&mut h);
    assert!(r.pictures_shown.is_empty() && r.web_pictures.is_empty());
    // Let show: what has come is, and nothing more is asked for.
    h.state_mut().ui.download_pictures = true;
    let r = request(&mut h);
    assert_eq!(r.pictures_shown, vec![id]);
    assert_eq!(r.web_pictures.keys().collect::<Vec<_>>(), ["https://pictures.example/a.png"]);
    assert!(asked.lock().unwrap().is_empty(), "printing fetches nothing");
}

#[test]
fn the_status_counts_the_pages_the_range_picks() {
    assert_eq!(pages_in_range("1", 10), 1);
    assert_eq!(pages_in_range("1-3, 5", 10), 4);
    assert_eq!(pages_in_range("2-4,3-5", 10), 4, "a page once");
    assert_eq!(pages_in_range("8-99, 20", 10), 3, "none past the last");
    assert_eq!(pages_in_range("11", 10), 0);
}

/// #2431: a range of a print cut at the most pages says the pages it picks, and how many the print
/// kept, apart.
#[test]
fn the_report_of_a_cut_print_keeps_its_count_apart_from_the_range() {
    let said = printing_said(2, 2000, true);
    assert!(said.starts_with("Printing 2 pages on {printer}") && said.contains("Only the first 2000 pages"), "{said}");
    assert_eq!(printing_said(3, 3, false), "Printing 3 pages on {printer}");
}

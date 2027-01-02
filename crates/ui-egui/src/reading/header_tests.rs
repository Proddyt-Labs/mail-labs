// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the message header shares its row between the sender's name, address, tag and date (#630).

use egui::{Pos2, Rect, vec2};
use mailcraft_model::Address;

use super::header_date_on_own_line;
use super::tests::{app_with, select, web_message, window};

#[test]
fn a_very_narrow_row_puts_the_date_on_its_own_line() {
    assert!(header_date_on_own_line(250.0, 130.0));
    assert!(!header_date_on_own_line(600.0, 130.0));
}

/// (#630) At a narrow width the name, the address, the External tag and the date are drawn
/// apart, never over one another.
#[test]
fn a_narrow_pane_draws_the_sender_the_tag_and_the_date_apart() {
    use egui_kittest::kittest::Queryable as _;
    let email = "newsletter.monthly.updates@harborbooks-and-stationery.example";
    for width in [960.0, 1060.0, 1280.0] {
        let mut m = super::tests::web_message(0, email, "Long", &[]);
        m.from = mailcraft_model::Address::new("Harbor Books and Stationery Supplies", email);
        let (app, ids) = super::tests::app_with(vec![m]);
        let mut harness = super::tests::window(app, (width, 800.0));
        super::tests::select(&mut harness, ids[0]);
        harness.run_steps(3);
        let tag = harness.state().hit.rect("externalTag", ids[0]).expect("the External tag is shown");
        let name = harness.get_by_label_contains("Harbor Books").rect();
        let address = harness.get_by_label_contains("<newsletter").rect();
        let date = harness.get_by_label_contains("2026").rect();
        let parts = [("name", name), ("address", address), ("tag", tag), ("date", date)];
        for (i, (a, ra)) in parts.iter().enumerate() {
            for (b, rb) in &parts[i + 1..] {
                assert!(!ra.shrink(0.5).intersects(rb.shrink(0.5)), "{width}: {a} {ra:?} over {b} {rb:?}");
            }
        }
    }
}

/// A short sender name keeps its width when the address needs a separate line.
#[test]
fn a_compact_pane_gives_the_address_its_own_line() {
    use egui_kittest::kittest::Queryable as _;

    let email = "maya.okafor@long-name.example";
    let mut message = super::tests::web_message(0, email, "Sender details", &[]);
    message.from = mailcraft_model::Address::new("Maya Okafor", email);
    let (app, ids) = super::tests::app_with(vec![message]);
    let mut h = super::tests::window(app, (1280.0, 800.0));
    super::tests::select(&mut h, ids[0]);
    let name = |h: &egui_kittest::Harness<'static, crate::MailApp>| h.get_by_label("Maya Okafor").rect();
    let wide = name(&h);
    h.set_size(egui::vec2(850.0, 700.0));
    h.run_steps(5);
    let narrow = name(&h);
    let address = h.get_by_label("<maya.okafor@long-name.example>").rect();
    assert!((wide.width() - narrow.width()).abs() < 1.0, "{wide:?} → {narrow:?}");
    assert!(address.min.y >= narrow.max.y - 0.5, "{narrow:?} and {address:?}");
}

#[test]
fn reading_actions_keep_their_labels_on_narrow_and_wide_panes() {
    use egui_kittest::kittest::Queryable as _;
    for width in [960.0, 1600.0] {
        let message = super::tests::web_message(0, "sender@example.org", "A readable subject", &[]);
        let (app, ids) = super::tests::app_with(vec![message]);
        let mut h = super::tests::window(app, (width, 800.0));
        super::tests::select(&mut h, ids[0]);
        h.run_steps(3);
        let react = h.state().hit.rect("react", ids[0]).expect("the reading pane is visible");
        let actions: Vec<_> = super::ACTIONS
            .iter()
            .map(|(_, label, _)| {
                h.get_all_by_role_and_label(egui::accesskit::Role::Button, tl!(label))
                    .map(|node| node.rect())
                    .min_by(|a, b| (a.center().y - react.center().y).abs().total_cmp(&(b.center().y - react.center().y).abs()))
                    .expect("labeled message action")
            })
            .collect();
        for (index, rect) in actions.iter().enumerate() {
            assert!(rect.right() <= width && rect.width() > 30.0);
            assert!(!rect.intersects(react));
            assert!(actions[index + 1..].iter().all(|other| !rect.intersects(*other)));
        }
    }
}

#[test]
fn reading_actions_share_a_short_subject_row_and_follow_a_long_subject() {
    use egui_kittest::kittest::Queryable as _;
    for dark in [false, true] {
        for (width, subject, below) in [
            (1600.0, "Short subject", false),
            (960.0, "A longer subject that requires room above the labeled reply and forwarding actions", true),
            (1600.0, &"Long subject ".repeat(44), true),
        ] {
            let message = super::tests::web_message(0, "sender@example.org", subject, &[]);
            let (mut app, ids) = super::tests::app_with(vec![message]);
            app.execute("ui.theme", serde_json::json!({"value": if dark { "dark" } else { "light" }})).unwrap();
            let mut h = super::tests::window(app, (width, 800.0));
            super::tests::select(&mut h, ids[0]);
            h.run_steps(3);
            let subject_rect = h.get_by_label(subject).rect();
            let action = h.state().hit.rect("react", ids[0]).unwrap();
            let mut controls = vec![action];
            controls.extend(super::ACTIONS.iter().map(|(_, label, _)| {
                h.get_all_by_role_and_label(egui::accesskit::Role::Button, tl!(label))
                    .map(|node| node.rect())
                    .min_by(|a, b| (a.center().y - action.center().y).abs().total_cmp(&(b.center().y - action.center().y).abs()))
                    .expect("a labeled reading action")
            }));
            for (index, rect) in controls.iter().enumerate() {
                assert!(rect.left() >= subject_rect.left() && rect.right() <= width, "{width}: {rect:?}");
                assert!(controls[index + 1..].iter().all(|other| !rect.shrink(0.5).intersects(other.shrink(0.5))));
            }
            if below {
                assert!(action.top() >= subject_rect.bottom(), "{subject_rect:?} {action:?}");
            } else {
                assert!(action.center().y >= subject_rect.top() && action.center().y <= subject_rect.bottom(), "{subject_rect:?} {action:?}");
            }
        }
    }
}

// ---- a To, Cc or Bcc line that is cut short (#2734) ----

type Window = egui_kittest::Harness<'static, crate::MailApp>;

fn people(count: usize) -> Vec<Address> {
    (0..count).map(|n| Address::new(format!("Person Number{n}"), format!("person{n}@example.org"))).collect()
}

fn message(cc: usize) -> mailcraft_model::Message {
    let mut m = web_message(0, "sender@example.org", "Planning", &[]);
    m.cc = people(cc);
    m
}

fn click(h: &mut Window, at: Pos2) {
    h.event(egui::Event::PointerMoved(at));
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
}

fn toggle(h: &Window, id: u64) -> Option<Rect> {
    h.state().hit.rect("ccToggle", id)
}

fn cc_line(h: &Window) -> Rect {
    use egui_kittest::kittest::Queryable as _;
    h.get_by_label_contains("Cc: ").rect()
}

fn press(h: &mut Window, id: u64) {
    press_kind(h, "ccToggle", id);
}

fn press_kind(h: &mut Window, kind: &str, id: u64) {
    let at = h.state().hit.rect(kind, id).expect("the control is drawn").center();
    click(h, at);
}

/// Drag across `line` from its start to its end, then Ctrl+C: what was copied.
fn drag_and_copy(h: &mut Window, line: Rect) -> String {
    let (from, to) = (line.left_top() + vec2(1.0, 2.0), line.right_bottom() - vec2(1.0, 2.0));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(egui::Event::PointerMoved(from));
    h.step();
    h.event(button(from, true));
    h.step();
    for n in 1..=5 {
        h.event(egui::Event::PointerMoved(from + (to - from) * (n as f32 / 5.0)));
        h.step();
    }
    h.event(button(to, false));
    h.step();
    h.event(egui::Event::Copy);
    h.step();
    h.output()
        .platform_output
        .commands
        .iter()
        .rev()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(text) => Some(text.replace("\r\n", "\n")),
            _ => None,
        })
        .unwrap_or_default()
}

fn shown(cc: usize) -> (Window, u64) {
    let (app, ids) = app_with(vec![message(cc)]);
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    (h, ids[0])
}

#[test]
fn a_cut_line_has_a_control_that_wraps_it_in_full_and_folds_it_again() {
    use egui_kittest::kittest::Queryable as _;
    let (mut h, id) = shown(60);
    let control = toggle(&h, id).expect("a cut line has a control");
    let line = cc_line(&h);
    assert!(line.height() < 20.0, "one line: {line:?}");
    assert!(line.right() <= control.left() + 0.5, "the control is at the end: {line:?} {control:?}");
    assert!(h.query_by_label_contains("and 10 more").is_some(), "the cap is as before");
    press(&mut h, id);
    let wrapped = cc_line(&h);
    assert!(wrapped.height() > 3.0 * line.height(), "wrapped over lines: {line:?} → {wrapped:?}");
    assert!(wrapped.right() <= toggle(&h, id).expect("still there to fold it").left() + 0.5);
    press(&mut h, id);
    assert!((cc_line(&h).height() - line.height()).abs() < 0.5, "folded again");
}

#[test]
fn a_line_that_fits_has_no_control() {
    let (h, id) = shown(1);
    assert!(toggle(&h, id).is_none());
    assert!(h.state().hit.rect("toToggle", id).is_none());
}

#[test]
fn another_message_has_its_lines_folded() {
    let (app, ids) = app_with(vec![message(60), message(60)]);
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    let folded = cc_line(&h).height();
    press(&mut h, ids[0]);
    assert!(cc_line(&h).height() > 3.0 * folded);
    select(&mut h, ids[1]);
    assert!((cc_line(&h).height() - folded).abs() < 0.5, "the next message is folded");
    select(&mut h, ids[0]);
    assert!((cc_line(&h).height() - folded).abs() < 0.5, "and so is the first when it is read again");
}

#[test]
fn a_wrapped_line_can_still_be_selected_and_copied_whole() {
    let (mut h, id) = shown(60);
    let folded = cc_line(&h).height();
    press(&mut h, id);
    let line = cc_line(&h);
    assert!(line.height() > 3.0 * folded, "the line is wrapped before it is selected: {folded} → {}", line.height());
    let text = drag_and_copy(&mut h, line);
    assert!(text.starts_with("Cc: ") && text.contains("Number49 <") && text.contains("and 10 more"), "{text}");
}

#[test]
fn a_name_of_two_hundred_kilobytes_is_cut_and_laid_out_only_in_part() {
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    let mut m = web_message(0, "sender@example.org", "Planning", &[]);
    m.cc = vec![Address::new("x".repeat(200_000), "big@example.org")];
    let (app, ids) = app_with(vec![m]);
    let mut h = window(app, (1280.0, 800.0));
    let started = std::time::Instant::now();
    select(&mut h, ids[0]);
    h.run_steps(3);
    assert!(toggle(&h, ids[0]).is_some(), "a line too long to be measured is cut");
    press(&mut h, ids[0]);
    let node = h.get_by_label_contains("Cc: ");
    let data = node.accesskit_node().data().clone();
    let shown = data.label().map_or(0, str::len).max(data.value().map_or(0, str::len));
    assert!(shown > 0 && shown <= 8_192 + 16, "only a bounded part is laid out: {shown} bytes");
    assert!(started.elapsed() < std::time::Duration::from_secs(30), "{:?}", started.elapsed());
}

#[test]
fn an_open_line_scrolls_and_leaves_the_body_in_sight_in_a_short_window() {
    use egui_kittest::kittest::Queryable as _;
    let (app, ids) = app_with(vec![message(60)]);
    let mut h = window(app, (1280.0, 460.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    let folded = h.get_by_label_contains("This message has no text").rect();
    press(&mut h, ids[0]);
    let body = h.get_by_label_contains("This message has no text").rect();
    let line = cc_line(&h);
    assert!(body.min.y < folded.min.y + 60.0, "the open line takes at most its own height: {folded:?} → {body:?}");
    assert!(line.height() > body.min.y - folded.min.y, "and the line is longer than that: it scrolls");
}

#[test]
fn a_message_whose_body_is_not_here_is_not_said_to_have_no_text() {
    use egui_kittest::kittest::Queryable as _;
    let empty = web_message(0, "sender@example.org", "Empty", &[]);
    let server = Some(mailcraft_model::sync::ServerMessage { id: "M0".into(), folder: "F1".into(), ..Default::default() });
    let waiting = mailcraft_model::Message { unfetched: true, server, subject: "Waiting".into(), ..empty.clone() };
    let too_large = mailcraft_model::Message { not_downloaded: 5_000_000, subject: "Too large".into(), ..waiting.clone() };
    for (m, said) in [(waiting, "Only the beginning of this message is here"), (too_large, "This message is too large to download")] {
        let (app, ids) = app_with(vec![m]);
        let mut h = window(app, (1280.0, 800.0));
        select(&mut h, ids[0]);
        h.run_steps(3);
        assert!(h.query_by_label_contains(said).is_some(), "{said}");
        assert!(h.query_by_label_contains("This message has no text").is_none(), "{said}");
    }
    let (app, ids) = app_with(vec![empty]);
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    assert!(h.query_by_label_contains("This message has no text").is_some(), "one that is here and empty still is");
}

#[test]
fn open_lines_together_leave_the_body_in_sight_in_a_short_window() {
    use egui_kittest::kittest::Queryable as _;
    let mut m = message(60);
    m.to = people(60);
    let (app, ids) = app_with(vec![m]);
    let mut h = window(app, (1280.0, 460.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    press_kind(&mut h, "toToggle", ids[0]);
    press_kind(&mut h, "ccToggle", ids[0]);
    let body = h.get_by_label_contains("This message has no text").rect();
    assert!(body.max.y <= 460.0 - 60.0, "the body is in sight with To and Cc open: {body:?}");
}

#[test]
fn a_press_on_a_line_under_an_open_one_is_for_that_line() {
    let mut m = message(2);
    m.to = people(60);
    let (app, ids) = app_with(vec![m]);
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    press_kind(&mut h, "toToggle", ids[0]);
    let cc = cc_line(&h);
    let text = drag_and_copy(&mut h, cc);
    assert!(text.starts_with("Cc: "), "{text}");
}

#[test]
fn a_line_too_long_to_measure_is_cut_without_being_measured() {
    let long = "x".repeat(super::RECIPIENTS_MEASURED + 1);
    assert!(super::is_cut(&long, || panic!("measured"), 1.0e9));
    assert!(!super::is_cut("short", || (10.0, 1), 100.0));
    assert!(super::is_cut("short", || (200.0, 1), 100.0));
    assert!(super::is_cut("two\nrows", || (10.0, 2), 100.0));
}

#[test]
fn a_name_with_a_line_break_in_it_is_on_the_line_whole_and_needs_no_control() {
    let mut m = web_message(0, "sender@example.org", "Planning", &[]);
    m.cc = vec![Address::new("Alice\nBob", "a@example.org")];
    let (app, ids) = app_with(vec![m]);
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    // A name is shown on one line (#454), so the line of one row shows all of it.
    assert!(toggle(&h, ids[0]).is_none(), "nothing is cut, so there is no control");
    let cc = cc_line(&h);
    let text = drag_and_copy(&mut h, cc);
    assert!(text.contains("Alice Bob"), "{text}");
}

#[test]
fn opening_a_line_lets_go_of_what_was_selected_in_the_header() {
    let (mut h, id) = shown(60);
    let cc = cc_line(&h);
    let _ = drag_and_copy(&mut h, cc);
    assert!(h.state().text_selection.at(super::Place::Pane).is_some(), "something is selected");
    press(&mut h, id);
    assert!(h.state().text_selection.at(super::Place::Pane).is_none(), "and not after the line was opened");
}

#[test]
fn an_open_line_over_the_cap_keeps_how_many_more_there_are() {
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    let mut m = web_message(0, "sender@example.org", "Planning", &[]);
    m.cc = (0..60).map(|n| Address::new("y".repeat(200), format!("p{n}@example.org"))).collect();
    let (app, ids) = app_with(vec![m]);
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    press(&mut h, ids[0]);
    let data = h.get_by_label_contains("Cc: ").accesskit_node().data().clone();
    let shown = data.label().unwrap_or_default().to_string() + data.value().unwrap_or_default();
    assert!(shown.ends_with("and 10 more"), "{}", shown.chars().rev().take(40).collect::<String>());
}

// ---- what a line that was opened copies (#3071) ----

/// A line of more than [`super::RECIPIENTS_OPEN_BYTES`], opened, with a Bcc line under it, and
/// all of its names as it has them folded.
fn opened_long_line() -> (Window, String) {
    opened_line_of(&long_names())
}

/// Sixty people with long names.
fn long_names() -> Vec<Address> {
    (0..60).map(|n| Address::new("y".repeat(200), format!("p{n}@example.org"))).collect()
}

/// [`long_names`], one of them so that the line is cut in it, just before the words that end the
/// line, and goes on after them. (No one name is long enough for that by itself, #454.)
fn names_cut_before_the_same_words() -> Vec<Address> {
    let cut = (30..45).flat_map(|at| (1..=180).flat_map(move |length| [150, 200].map(|first| (at, length, first))));
    cut.map(|(at, length, first)| {
        let mut people = long_names();
        people[0].name = "y".repeat(first);
        people[at].name = format!("{}…; and 10 moreZ", "y".repeat(length));
        people
    })
    .find(|people| mailcraft_model::format_list_capped(people, super::SHOWN_NAMES).0.find('…') == Some(super::RECIPIENTS_OPEN_BYTES))
    .expect("one of them is cut there")
}

/// The same line, of `people`.
fn opened_line_of(people_on_it: &[Address]) -> (Window, String) {
    let mut m = web_message(0, "sender@example.org", "Planning", &[]);
    m.cc = people_on_it.to_vec();
    m.bcc = people(1);
    let (names, _) = mailcraft_model::format_list_capped(&m.cc, super::SHOWN_NAMES);
    let (app, ids) = app_with(vec![m]);
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, ids[0]);
    h.run_steps(3);
    press(&mut h, ids[0]);
    (h, format!("Cc: {names}; and 10 more"))
}

#[test]
fn an_opened_line_says_where_its_names_are_cut() {
    for names in ["y".repeat(9_000), "é".repeat(9_000), "…".repeat(9_000), format!("a{}", "é".repeat(9_000))] {
        let (text, cut) = super::opened("Cc: {names}", &names, "; and 2 more");
        let start: String = text.chars().take(cut).collect();
        assert_eq!(text.strip_prefix(&start), Some("…; and 2 more"));
        assert!(format!("Cc: {names}").starts_with(&start) && start.len() > super::RECIPIENTS_OPEN_BYTES);
    }
}

/// Drag over the whole of the Cc line, into the line under it: what was copied of the Cc line.
fn copy_all_of_cc(h: &mut Window) -> String {
    use egui_kittest::kittest::Queryable as _;
    let from = cc_line(h).min;
    let under = h.get_by_label_contains("Bcc: ").rect();
    let copied = drag_and_copy(h, Rect::from_min_max(from, under.max));
    copied.split_once("\nBcc: ").map(|(cc, _)| cc.to_string()).unwrap_or(copied)
}

/// What the open Cc line shows.
fn cc_shown(h: &Window) -> String {
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    let data = h.get_by_label_contains("Cc: ").accesskit_node().data().clone();
    data.label().unwrap_or_default().to_string() + data.value().unwrap_or_default()
}

#[test]
fn a_line_opened_in_part_is_copied_with_all_its_names_when_all_of_it_is_selected() {
    let (mut h, whole) = opened_long_line();
    assert!(whole.len() > super::RECIPIENTS_OPEN_BYTES && !cc_shown(&h).contains("p49@"), "only a part of it is shown");
    assert_eq!(copy_all_of_cc(&mut h), whole);
}

#[test]
fn a_part_of_a_line_opened_in_part_is_copied_as_it_is_shown() {
    use egui_kittest::kittest::Queryable as _;
    let (mut h, whole) = opened_long_line();
    let shown = cc_shown(&h);
    let cc = cc_line(&h);
    // From its start to the middle of its second row ("Cc: " is alone on the first).
    let middle = Pos2::new(cc.center().x, cc.min.y + 22.0);
    let copied = drag_and_copy(&mut h, Rect::from_min_max(cc.min, middle));
    assert!(copied.starts_with("Cc: y") && shown.starts_with(&copied), "{copied}");
    // From there to the line under it: the rest of the names, past what is shown.
    let bcc = h.get_by_label_contains("Bcc: ").rect();
    let copied = drag_and_copy(&mut h, Rect::from_min_max(middle, bcc.max));
    let (rest, under) = copied.split_once('\n').expect("both lines");
    assert!(whole.ends_with(rest) && rest.len() > shown.len() && rest.starts_with('y'), "{rest}");
    assert!(under.starts_with("Bcc: "), "{under}");
}

#[test]
fn a_drag_from_past_the_start_of_an_opened_line_copies_the_rest_of_its_names() {
    use egui_kittest::kittest::Queryable as _;
    let (mut h, whole) = opened_long_line();
    // The left edge of the second row: \"Cc: \" is alone on the first.
    let from = cc_line(&h).min + vec2(0.0, 20.0);
    let bcc = h.get_by_label_contains("Bcc: ").rect();
    let copied = drag_and_copy(&mut h, Rect::from_min_max(from, bcc.max));
    let (cc, _) = copied.split_once("\nBcc: ").expect("both lines");
    assert_eq!(Some(cc), whole.strip_prefix("Cc: "));
}

#[test]
fn a_drag_within_how_many_more_there_are_copies_only_that() {
    drag_within_how_many_more(&long_names(), false);
    drag_within_how_many_more(&names_cut_before_the_same_words(), true);
}

fn drag_within_how_many_more(people_on_it: &[Address], goes_on: bool) {
    use egui_kittest::kittest::Queryable as _;
    let (mut h, whole) = opened_line_of(people_on_it);
    if goes_on {
        assert!(whole.starts_with(&cc_shown(&h)), "the name goes on as the line ends");
    }
    h.event(egui::Event::PointerMoved(cc_line(&h).min + vec2(30.0, 30.0)));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -100_000.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    h.run_steps(30);
    let line = cc_line(&h);
    let bcc = h.get_by_label_contains("Bcc: ").rect();
    assert!(line.max.y <= bcc.min.y + 0.5, "scrolled to the end: {line:?} {bcc:?}");
    // Leftwards along the last row, to the first place with something of the line after it.
    let copied = (1..200)
        .map(|n| {
            let from = Pos2::new(line.max.x - n as f32 * 4.0, line.max.y - 5.0);
            drag_and_copy(&mut h, Rect::from_min_max(from, bcc.max))
        })
        .find_map(|copied| copied.split_once("\nBcc: ").map(|(cc, _)| cc.to_string()).filter(|cc| cc.len() > 3))
        .expect("the end of the line is on its last row");
    assert!("…; and 10 more".ends_with(&copied), "{copied}");
}

#[test]
fn the_keyboard_opens_and_folds_a_line() {
    use egui_kittest::kittest::Queryable as _;
    let (mut h, id) = shown(60);
    let folded = cc_line(&h).height();
    h.get_by_label("Show more recipients").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(cc_line(&h).height() > 3.0 * folded);
    assert!(toggle(&h, id).is_some());
    h.key_press(egui::Key::Space);
    h.run_steps(3);
    assert!((cc_line(&h).height() - folded).abs() < 0.5);
}

/// The pictures for the pull request, in both themes, when `MAILCRAFT_SHOTS_DIR` names a folder.
#[test]
fn shots() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let dir = std::path::Path::new(&dir);
    let mut m = message(60);
    m.to = people(60);
    let (app, ids) = app_with(vec![m]);
    let id = ids[0];
    let mut h = window(app, (1280.0, 800.0));
    select(&mut h, id);
    h.run_steps(3);
    for step in ["folded", "wrapped", "short"] {
        if step == "short" {
            press_kind(&mut h, "toToggle", id);
            h.set_size(egui::vec2(1280.0, 460.0));
            h.run_steps(4);
        }
        for theme in ["light", "dark"] {
            h.state_mut().execute("ui.theme", serde_json::json!({"value": theme})).unwrap();
            h.run_steps(4);
            h.render().unwrap().save(dir.join(format!("recipients-{step}-{theme}.png"))).unwrap();
        }
        if step == "folded" {
            press(&mut h, id);
        }
    }
}

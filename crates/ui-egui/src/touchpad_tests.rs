// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, TouchPhase, vec2};

use crate::touchpad::*;

fn wheel(unit: MouseWheelUnit, phase: TouchPhase, modifiers: Modifiers) -> Event {
    Event::MouseWheel { unit, delta: vec2(4.0, -10.0), phase, modifiers, source: MouseWheelSource::Unknown }
}

fn plain(modifiers: Modifiers) -> Event {
    wheel(MouseWheelUnit::Point, TouchPhase::Move, modifiers)
}

/// The wheel deltas a pass of `ctx` is shown for `events` at `time`.
fn seen(ctx: &egui::Context, time: f64, events: Vec<Event>) -> Vec<egui::Vec2> {
    seen_in(ctx, egui::ViewportId::ROOT, time, events)
}

/// The same for the window `viewport`.
fn seen_in(ctx: &egui::Context, viewport: egui::ViewportId, time: f64, events: Vec<Event>) -> Vec<egui::Vec2> {
    let viewports = [(viewport, egui::ViewportInfo::default())].into_iter().collect();
    let input = egui::RawInput { viewport_id: viewport, viewports, time: Some(time), events, ..Default::default() };
    let mut deltas = Vec::new();
    let mut output = ctx.run_ui(input, |ui| {
        deltas = ui
            .input(|i| i.events.clone())
            .iter()
            .filter_map(|e| match e {
                Event::MouseWheel { delta, .. } => Some(*delta),
                _ => None,
            })
            .collect();
    });
    output.textures_delta.clear();
    deltas
}

fn with_gain(gain: f32) -> egui::Context {
    let ctx = egui::Context::default();
    install_with(&ctx, gain);
    ctx
}

const ONE: egui::Vec2 = vec2(4.0, -10.0);
const THREE: egui::Vec2 = vec2(12.0, -30.0);

#[test]
fn only_a_desktop_has_a_gain() {
    assert_eq!(gain(true), 3.0);
    assert_eq!(gain(false), 1.0);
}

#[test]
fn a_pass_shows_plain_and_shifted_points_multiplied_on_both_axes() {
    let ctx = with_gain(3.0);
    assert_eq!(seen(&ctx, 1.0, vec![plain(Modifiers::NONE), plain(Modifiers::SHIFT)]), vec![THREE, THREE]);
}

#[test]
fn a_gain_of_one_changes_nothing() {
    let ctx = with_gain(1.0);
    assert_eq!(seen(&ctx, 1.0, vec![plain(Modifiers::NONE)]), vec![ONE]);
}

#[test]
fn zoom_keys_keep_their_points() {
    for keys in [Modifiers::CTRL, Modifiers::COMMAND, Modifiers::MAC_CMD] {
        let ctx = with_gain(3.0);
        assert_eq!(seen(&ctx, 1.0, vec![plain(keys)]), vec![ONE]);
    }
}

#[test]
fn lines_and_pages_keep_their_points() {
    for unit in [MouseWheelUnit::Line, MouseWheelUnit::Page] {
        let ctx = with_gain(3.0);
        assert_eq!(seen(&ctx, 1.0, vec![wheel(unit, TouchPhase::Move, Modifiers::NONE)]), vec![ONE]);
    }
}

#[test]
fn a_zoom_stays_a_zoom_when_ctrl_is_let_go_during_the_gesture() {
    let ctx = with_gain(3.0);
    assert_eq!(seen(&ctx, 1.0, vec![wheel(MouseWheelUnit::Point, TouchPhase::Start, Modifiers::CTRL)]), vec![ONE]);
    assert_eq!(seen(&ctx, 1.1, vec![plain(Modifiers::NONE)]), vec![ONE]);
    assert_eq!(seen(&ctx, 1.2, vec![wheel(MouseWheelUnit::Point, TouchPhase::End, Modifiers::NONE)]), vec![ONE]);
    assert_eq!(seen(&ctx, 1.3, vec![plain(Modifiers::NONE)]), vec![THREE]);
}

#[test]
fn pressing_ctrl_during_a_scroll_makes_the_rest_a_zoom() {
    let ctx = with_gain(3.0);
    assert_eq!(seen(&ctx, 1.0, vec![wheel(MouseWheelUnit::Point, TouchPhase::Start, Modifiers::NONE)]), vec![THREE]);
    assert_eq!(seen(&ctx, 1.1, vec![plain(Modifiers::NONE)]), vec![THREE]);
    assert_eq!(seen(&ctx, 1.2, vec![plain(Modifiers::CTRL)]), vec![ONE]);
    assert_eq!(seen(&ctx, 1.3, vec![plain(Modifiers::NONE)]), vec![ONE]);
}

#[test]
fn a_gesture_that_went_quiet_is_forgotten() {
    let ctx = with_gain(3.0);
    seen(&ctx, 1.0, vec![wheel(MouseWheelUnit::Point, TouchPhase::Start, Modifiers::CTRL)]);
    assert_eq!(seen(&ctx, 1.3, vec![plain(Modifiers::NONE)]), vec![THREE]);
}

#[test]
fn moves_without_a_start_each_take_their_own_keys() {
    let ctx = with_gain(3.0);
    assert_eq!(seen(&ctx, 1.0, vec![plain(Modifiers::CTRL)]), vec![ONE]);
    assert_eq!(seen(&ctx, 1.1, vec![plain(Modifiers::NONE)]), vec![THREE]);
}

#[test]
fn a_gesture_is_kept_for_each_window() {
    let ctx = with_gain(3.0);
    let other = egui::ViewportId::from_hash_of("a window of its own");
    seen(&ctx, 1.0, vec![wheel(MouseWheelUnit::Point, TouchPhase::Start, Modifiers::CTRL)]);
    assert_eq!(seen_in(&ctx, other, 1.1, vec![plain(Modifiers::NONE)]), vec![THREE]);
    assert_eq!(seen(&ctx, 1.1, vec![plain(Modifiers::NONE)]), vec![ONE]);
}

#[test]
fn a_logic_pass_leaves_the_input_to_the_pass_that_takes_it() {
    let ctx = with_gain(3.0);
    let input = egui::RawInput { time: Some(1.0), events: vec![plain(Modifiers::NONE)], ..Default::default() };
    let _ = ctx.run_logic(&input, |_| {});
    assert_eq!(seen(&ctx, 1.0, input.events), vec![THREE]);
}

#[test]
fn every_window_is_multiplied() {
    let ctx = with_gain(3.0);
    let other = egui::ViewportId::from_hash_of("a window of its own");
    assert_eq!(seen_in(&ctx, other, 1.0, vec![plain(Modifiers::NONE)]), vec![THREE]);
}

#[test]
fn fingers_known_to_rest_on_a_trackpad_keep_a_zoom_for_longer() {
    let ctx = with_gain(3.0);
    let finger =
        |phase, modifiers| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: ONE, phase, modifiers, source: MouseWheelSource::Trackpad };
    seen(&ctx, 1.0, vec![finger(TouchPhase::Start, Modifiers::CTRL)]);
    assert_eq!(seen(&ctx, 1.6, vec![finger(TouchPhase::Move, Modifiers::NONE)]), vec![ONE]);
    assert_eq!(seen(&ctx, 3.0, vec![finger(TouchPhase::Move, Modifiers::NONE)]), vec![THREE]);
}

#[test]
fn what_is_published_defaults_to_one_and_refuses_nonsense() {
    let ctx = egui::Context::default();
    assert_eq!(published(&ctx), 1.0);
    for bad in [0.0, -3.0, f32::NAN, f32::INFINITY] {
        publish(&ctx, bad);
        assert_eq!(published(&ctx), 1.0);
    }
    publish(&ctx, 3.0);
    assert_eq!(published(&ctx), 3.0);
}

#[test]
fn a_pass_with_the_plugin_publishes_its_gain() {
    let ctx = with_gain(3.0);
    publish(&ctx, 1.0);
    seen(&ctx, 1.0, vec![]);
    assert_eq!(published(&ctx), 3.0);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How far a touchpad's two-finger scroll moves things on Linux and the BSDs (#2763). Under
//! Wayland the compositor hands over the fingers' own distance in points, which egui passes on
//! one for one, and that is about a third of what other programs there scroll for the same swipe
//! (the factor PdfCraft settled on in #8870; it is not measured here). So an egui plugin
//! multiplies the points of a plain scroll once, as each pass begins, in every window of the
//! program, the main one and those of their own alike. A zoom (Ctrl or Cmd held when the gesture
//! starts, or pressed during it) keeps its points for as long as egui takes the gesture to go
//! on, whatever happens to the key (the rule and the limits are egui's own), and so do lines,
//! pages, pinch and every other platform.
//!
//! Wayland may also send other smooth scrolling (a TrackPoint, a wheel that turns in fractions of
//! a notch) as points; if it does, it is multiplied too.
//!
//! The program installs the plugin ([`install`]); a window built without it (the tests', the
//! screenshot tool's) scrolls at egui's own speed.

use std::collections::HashMap;

use egui::{Event, MouseWheelSource, MouseWheelUnit, TouchPhase, ViewportId};

/// What a touchpad's points are multiplied by on Linux and the BSDs.
const DESKTOP_GAIN: f32 = 3.0;

/// egui's own limits (`input_state/wheel_state.rs`): a scroll action is over when no event has
/// come for this long, or for the longer one when fingers are known to rest on a trackpad.
const ACTION_TIMEOUT: f64 = 0.150;
const RESTING_FINGER_TIMEOUT: f64 = 1.0;

/// The most windows a gesture is remembered for.
const MOST_GESTURES: usize = 64;

/// The multiplier for a touchpad's points on the platform the program runs on.
pub(crate) fn gain(desktop: bool) -> f32 {
    if desktop { DESKTOP_GAIN } else { 1.0 }
}

/// Multiply a touchpad's points on this platform if it needs it: nothing is added elsewhere.
pub fn install(ctx: &egui::Context) {
    let gain = gain(cfg!(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly")));
    if gain != 1.0 {
        install_with(ctx, gain);
    }
}

pub(crate) fn install_with(ctx: &egui::Context, gain: f32) {
    publish(ctx, gain);
    ctx.add_plugin(Scroll { gain, gestures: HashMap::new() });
}

fn zoom_keys(modifiers: egui::Modifiers) -> bool {
    modifiers.ctrl || modifiers.command || modifiers.mac_cmd
}

/// What one window's scroll action is, as egui keeps it.
struct Gesture {
    /// Between a start and its end, and not gone quiet.
    touch: bool,
    /// The modifiers of the action make it a zoom.
    zoom: bool,
    last: f64,
    source: MouseWheelSource,
}

struct Scroll {
    gain: f32,
    gestures: HashMap<ViewportId, Gesture>,
}

impl Scroll {
    /// Whether the event is part of a zoom, by the rule egui's wheel state decides it: a start
    /// takes its own modifiers, a move in a gesture that is going on adds its to them, any other
    /// move takes its own, an end clears them.
    fn zooming(&mut self, viewport: ViewportId, time: f64, phase: TouchPhase, source: MouseWheelSource, held: bool) -> bool {
        if matches!(phase, TouchPhase::End | TouchPhase::Cancel) {
            return self.gestures.remove(&viewport).is_some_and(|gesture| gesture.zoom) || held;
        }
        if self.gestures.len() >= MOST_GESTURES && !self.gestures.contains_key(&viewport) {
            self.gestures.clear();
        }
        let gesture = self.gestures.entry(viewport).or_insert(Gesture { touch: false, zoom: false, last: f64::NEG_INFINITY, source });
        let timeout = if gesture.touch && gesture.source == MouseWheelSource::Trackpad { RESTING_FINGER_TIMEOUT } else { ACTION_TIMEOUT };
        let going = gesture.touch && phase != TouchPhase::Start && time - gesture.last <= timeout;
        gesture.zoom = if going { gesture.zoom || held } else { held };
        gesture.touch = phase == TouchPhase::Start || going;
        gesture.last = time;
        gesture.source = source;
        gesture.zoom
    }

    /// Multiply the points of the plain scrolls in `events`, the input of `viewport` at `time`.
    /// Returns what each wheel event was multiplied by, in order.
    fn amplify(&mut self, viewport: ViewportId, time: f64, events: &mut [Event]) -> Vec<f32> {
        let mut applied = Vec::new();
        if self.gain == 1.0 || !self.gain.is_finite() {
            return applied;
        }
        for event in events {
            let Event::MouseWheel { unit, delta, phase, modifiers, source } = event else { continue };
            let zoom = self.zooming(viewport, time, *phase, *source, zoom_keys(*modifiers));
            let factor = if *unit == MouseWheelUnit::Point && !zoom { self.gain } else { 1.0 };
            *delta *= factor;
            applied.push(factor);
        }
        applied
    }
}

impl egui::Plugin for Scroll {
    fn debug_name(&self) -> &'static str {
        "touchpad_scroll"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        publish(ctx, self.gain);
        let time = input.time.unwrap_or(0.0);
        let applied = self.amplify(input.viewport_id, time, &mut input.events);
        ctx.data_mut(|data| data.insert_temp(applied_slot(input.viewport_id), applied));
    }
}

fn slot() -> egui::Id {
    egui::Id::unique("touchpad_gain")
}

/// Tell the readers of the wheel's points what they are multiplied by.
pub(crate) fn publish(ctx: &egui::Context, gain: f32) {
    ctx.data_mut(|data| data.insert_temp(slot(), gain));
}

/// What the points of plain scrolls are multiplied by: one where nothing does.
pub(crate) fn published(ctx: &egui::Context) -> f32 {
    ctx.data(|data| data.get_temp::<f32>(slot())).filter(|gain| gain.is_finite() && *gain > 0.0).unwrap_or(1.0)
}

fn applied_slot(viewport: ViewportId) -> egui::Id {
    egui::Id::unique("touchpad_applied").with(viewport)
}

/// What each wheel event of this pass of `viewport` was multiplied by, in order: none where the
/// plugin didn't run (a zoom's points, for one, are left as they are).
pub(crate) fn applied(ctx: &egui::Context, viewport: ViewportId) -> Vec<f32> {
    ctx.data(|data| data.get_temp::<Vec<f32>>(applied_slot(viewport))).unwrap_or_default()
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The whole window without a screen, as the tests of this crate drive it: one place that makes
//! it, for what differs between them (its size, the time between its frames, the host services it
//! has). It holds no tests of its own.

use egui::Vec2;
use egui_kittest::Harness;
use mailcraft_engine::Session;

use crate::{MailApp, Services};

/// How a test's window is made: `TestWindow::new(1280.0, 800.0).show(app)`.
///
/// It draws the whole program (`MailApp::logic`, then `MailApp::ui`), one frame as it is made. A
/// test that draws a part of it, or that needs a renderer, makes its own harness.
pub(crate) struct TestWindow {
    size: Vec2,
    frame_time: Option<f32>,
}

impl TestWindow {
    /// A window `width` by `height` points, its frames as far apart as `egui_kittest` has them (a
    /// quarter of a second) unless [`Self::frame_time`] says otherwise.
    pub fn new(width: f32, height: f32) -> Self {
        TestWindow { size: Vec2::new(width, height), frame_time: None }
    }

    /// Frames `seconds` apart. What a click counts as depends on it: two clicks are a double click
    /// only when the frames between them take less time than egui allows, as at `1.0 / 60.0`.
    pub fn frame_time(mut self, seconds: f32) -> Self {
        self.frame_time = Some(seconds);
        self
    }

    /// The window over `app`, as the test has set it up (its services are the ones it was made
    /// with).
    pub fn show(self, app: MailApp) -> Harness<'static, MailApp> {
        let mut builder = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(self.size);
        if let Some(seconds) = self.frame_time {
            builder = builder.with_step_dt(seconds);
        }
        builder.build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        )
    }

    /// The window over `session` with the host services `services`, never saving by itself. `setup`
    /// runs before the first frame.
    pub fn open(self, session: Session, services: Services, setup: impl FnOnce(&mut MailApp)) -> Harness<'static, MailApp> {
        let mut app = MailApp::new(session, services);
        app.autosave = false;
        setup(&mut app);
        self.show(app)
    }
}

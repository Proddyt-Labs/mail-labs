// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Starting the window on Windows so that a graphics error never ends the program with a panic:
//! what the graphics device reports is noted instead ([`Troubles`]), a window that can't be drawn
//! with one graphics system is tried with the other ([`start`]), and when neither works MailCraft
//! says so in plain words and exits ([`cannot_draw`]).
//!
//! wgpu ends the program for every error nobody asked to hear about, and eframe never asks: it
//! creates the device and its first pipelines in one step, with no place between the two to put a
//! handler. So the device is created here ([`open_device`]) and given to eframe with its handler.
//!
//! Where this came from: 32-bit MailCraft ended at every start, as wgpu-hal lays out the
//! description of a pipeline (`D3D12_PIPELINE_STATE_STREAM_DESC`) with every part at a multiple of
//! 8 bytes, where Windows looks for it at a multiple of a pointer's size, 4 in a 32-bit program:
//! Windows answers "The parameter is incorrect" to every pipeline. Our fork of wgpu (`Cargo.toml`)
//! has that put right; a driver that refuses something else still ends here, not in a panic.
//!
//! OpenGL and DirectX 12 only: wgpu's Vulkan backend is not tried (a debug build of a 32-bit
//! program was seen to abort in it).
// Built and tested everywhere, called on Windows alone.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use eframe::{
    AppCreator, NativeOptions,
    egui_wgpu::{WgpuSetup, WgpuSetupExisting},
    wgpu::{Backends, DeviceLostReason, Dx12SwapchainKind, RequestAdapterOptions},
};

use crate::block_on::block_on;
use crate::graphics;

/// Most errors of one device that are written to the log: a broken driver can report one for every
/// frame.
const MAX_LOGGED: usize = 20;

#[derive(Default)]
struct Noted {
    first: Option<String>,
    count: usize,
}

/// What a graphics device reported, for the window that draws with it.
#[derive(Clone, Default)]
pub struct Troubles(Arc<Mutex<Noted>>);

impl Troubles {
    /// Notes an error, and logs it unless there were too many.
    pub fn note(&self, error: &str) {
        let count = {
            let mut noted = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            noted.count = noted.count.saturating_add(1);
            if noted.first.is_none() {
                noted.first = Some(error.to_owned());
            }
            noted.count
        };
        if count <= MAX_LOGGED {
            log::error!("graphics: {error}");
        }
        if count == MAX_LOGGED {
            log::error!("graphics: further errors are not logged");
        }
    }

    /// The first error noted, if there was one.
    pub fn first(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).first.clone()
    }

    /// Hears every error of `device` that nothing else catches, in place of wgpu's own handler,
    /// which panics; and that the device is lost, which wgpu tells nobody else: it only leaves a
    /// device that does nothing, and egui panics at the first frame drawn with it.
    pub fn listen_to(&self, device: &eframe::wgpu::Device) {
        let troubles = self.clone();
        device.on_uncaptured_error(Arc::new(move |error: eframe::wgpu::Error| troubles.note(&error.to_string())));
        let troubles = self.clone();
        device.set_device_lost_callback(move |reason, message| troubles.lost(reason, &message));
    }

    /// Notes that the device is lost (a driver that was reset, or that failed in a way wgpu doesn't
    /// know), unless the program let go of it itself.
    fn lost(&self, reason: DeviceLostReason, message: &str) {
        if reason != DeviceLostReason::Destroyed {
            self.note(&format!("the graphics device is lost: {message}"));
        }
    }
}

/// How the window is to be drawn, chosen before it is made.
#[derive(Clone, Copy, Debug)]
pub struct Drawing {
    /// The backends to try first ([`graphics::choose_backends`]).
    pub backends: Backends,
    /// What may be tried when those can't draw the window ([`graphics::choose_fallback`]).
    pub fallback: Backends,
    pub presentation: Dx12SwapchainKind,
}

/// The backend of `fallback` to try once those in `tried` didn't work.
pub fn next_backends(fallback: Backends, tried: Backends) -> Option<Backends> {
    [Backends::DX12, Backends::GL].into_iter().find(|b| fallback.contains(*b) && !tried.intersects(*b))
}

/// One try at the window: the backends that are done with if it failed, and how it ended.
pub type Tried = (Backends, Result<(), String>);

/// Why there is no window: what each try said.
#[derive(Debug, PartialEq, Eq)]
pub struct NoWindow(pub Vec<String>);

/// Makes the window with `attempt`, given the backends to draw with, where to note the device's
/// errors, and the app's creator: with `first`, then with what `fallback` allows.
///
/// The app is made only once the device has reported nothing, so another try starts from the
/// beginning; from then on the window is running and `attempt`'s end is the program's.
pub fn start<'a>(
    first: Backends,
    fallback: Backends,
    creator: AppCreator<'a>,
    mut attempt: impl FnMut(Backends, &Troubles, AppCreator<'a>) -> Tried,
) -> Result<Result<(), String>, NoWindow> {
    let waiting = Rc::new(RefCell::new(Some(creator)));
    let mut said = Vec::new();
    let mut tried = Backends::empty();
    let mut next = Some(first);
    while let Some(backends) = next {
        let troubles = Troubles::default();
        let (app, seen) = (Rc::clone(&waiting), troubles.clone());
        let guarded: AppCreator<'a> = Box::new(move |cc| {
            if let Some(error) = seen.first() {
                return Err(error.into());
            }
            // (Taken out first: making the app may take a while and must not hold the cell.)
            let creator = app.borrow_mut().take();
            creator.ok_or("the window was already made")?(cc)
        });
        let ended = catch_unwind(AssertUnwindSafe(|| attempt(backends, &troubles, guarded)));
        if waiting.borrow().is_none() {
            // The window was there: how it ended is not about its start.
            return match ended {
                Ok((_, result)) => Ok(result),
                Err(panic) => resume_unwind(panic),
            };
        }
        next = match ended {
            Ok((done, result)) => {
                let why = troubles.first().or(result.err()).unwrap_or_else(|| "the window closed before it was made".into());
                log::warn!("graphics: no window with {backends:?}: {why}");
                said.push(format!("{backends:?}: {why}"));
                // (Always at least what was asked for or part of it, so this ends.)
                tried |= if done.is_empty() { backends } else { done };
                next_backends(fallback, tried)
            }
            // The last-resort guard: the event loop may have been left half way, so no other try.
            Err(_) => {
                said.push(format!("{backends:?}: a panic (see the log)"));
                None
            }
        };
    }
    Err(NoWindow(said))
}

/// The device eframe would create for `options`, with `troubles` hearing its errors, and the
/// backend it draws with. An error comes with the backends it rules out: all of them when there is
/// no adapter, and only the adapter's own when that one refused to make a device.
pub fn open_device(options: &NativeOptions, troubles: &Troubles) -> Result<(WgpuSetupExisting, Backends), (Backends, String)> {
    let setup = &options.wgpu_options.wgpu_setup;
    let WgpuSetup::CreateNew(create) = setup else {
        return Err((Backends::empty(), "the graphics device was already made".into()));
    };
    let instance = block_on(setup.new_instance());
    let wanted = RequestAdapterOptions { power_preference: create.power_preference, ..Default::default() };
    let adapter = block_on(instance.request_adapter(&wanted)).map_err(|e| (create.instance_descriptor.backends, e.to_string()))?;
    let backend = Backends::from(adapter.get_info().backend);
    let (device, queue) = block_on(adapter.request_device(&(create.device_descriptor)(&adapter))).map_err(|e| (backend, e.to_string()))?;
    troubles.listen_to(&device);
    Ok((WgpuSetupExisting { instance, adapter, device, queue }, backend))
}

/// `options` for a window drawn with `backends`.
fn options_for(options: &NativeOptions, backends: Backends, presentation: Dx12SwapchainKind) -> NativeOptions {
    let mut options = options.clone();
    graphics::configure_backends(&mut options, backends);
    graphics::configure_presentation(&mut options, backends, presentation);
    options
}

/// Runs the window with `drawing`, and with the other graphics system when that one can't draw it.
/// When none can, says so ([`cannot_draw`]) and answers an error.
pub fn run(options: &NativeOptions, drawing: Drawing, creator: AppCreator<'_>) -> eframe::Result {
    let ended = start(drawing.backends, drawing.fallback, creator, |backends, troubles, creator| {
        let mut options = options_for(options, backends, drawing.presentation);
        match open_device(&options, troubles) {
            Ok((existing, used)) => {
                options.wgpu_options.wgpu_setup = WgpuSetup::Existing(existing);
                (used, eframe::run_native("MailCraft", options, creator).map_err(|e| e.to_string()))
            }
            Err((done, why)) => (done, Err(why)),
        }
    });
    match ended {
        Ok(result) => result.map_err(|e| eframe::Error::AppCreation(e.into())),
        Err(NoWindow(said)) => {
            log::error!("graphics: the window can't be drawn on this computer ({})", said.join("; "));
            cannot_draw();
            Err(eframe::Error::AppCreation("the window can't be drawn on this computer (see the log)".into()))
        }
    }
}

/// Said when no graphics system that may be tried can draw the window. It names none: which were
/// tried differs (`WGPU_BACKEND`, [`graphics::choose_fallback`]) and is in the log.
fn cannot_draw() {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("MailCraft")
        .set_description("MailCraft can't draw its window on this computer. Your mail is not affected. Installing the latest driver for the graphics card may help.")
        .show();
}

#[cfg(test)]
#[path = "graphics_start_tests.rs"]
mod graphics_start_tests;

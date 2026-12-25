// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A graphics error at the start: noted, not a panic; another graphics system tried; the app made
//! once, by the try that works.

use super::*;
use eframe::wgpu::{BufferDescriptor, BufferUsages, Instance, InstanceDescriptor};
use std::cell::Cell;

const BOTH: Backends = Backends::DX12.union(Backends::GL);

struct Nothing;
impl eframe::App for Nothing {
    fn ui(&mut self, _: &mut egui::Ui, _: &mut eframe::Frame) {}
}

/// A creator that counts how often the app is made.
fn counting(made: &Rc<Cell<usize>>) -> AppCreator<'static> {
    let made = Rc::clone(made);
    Box::new(move |_| {
        made.set(made.get() + 1);
        Ok(Box::new(Nothing))
    })
}

/// eframe's part: it makes the app once the device and the surface are there.
fn make(creator: AppCreator<'_>) -> Result<(), String> {
    let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
    creator(&cc).map(|_| ()).map_err(|e| e.to_string())
}

/// A device of wgpu's own stand-in for a graphics card, which draws nothing.
fn stand_in_device() -> eframe::wgpu::Device {
    stand_in_device_and_queue().0
}

fn stand_in_device_and_queue() -> (eframe::wgpu::Device, eframe::wgpu::Queue) {
    let mut descriptor = InstanceDescriptor { backends: Backends::NOOP, ..InstanceDescriptor::new_without_display_handle() };
    descriptor.backend_options.noop.enable = true;
    let instance = Instance::new(descriptor);
    let adapter = block_on(instance.request_adapter(&RequestAdapterOptions::default())).unwrap();
    block_on(adapter.request_device(&Default::default())).unwrap()
}

/// Asks `device` for a buffer it refuses.
fn refused(device: &eframe::wgpu::Device) {
    let size = device.limits().max_buffer_size + 4;
    let _ = device.create_buffer(&BufferDescriptor { label: None, size, usage: BufferUsages::VERTEX, mapped_at_creation: false });
}

#[test]
fn an_error_of_the_device_is_noted_and_does_not_panic() {
    let device = stand_in_device();
    // As eframe leaves it, the same error ends the program.
    assert!(catch_unwind(AssertUnwindSafe(|| refused(&device))).is_err());
    let troubles = Troubles::default();
    troubles.listen_to(&device);
    assert_eq!(troubles.first(), None);
    refused(&device);
    let first = troubles.first().unwrap();
    assert!(!first.is_empty());
    troubles.note("a later one");
    assert_eq!(troubles.first(), Some(first));
}

#[test]
fn a_device_that_reports_an_error_gives_way_to_the_other_backend() {
    // 32-bit MailCraft: DirectX 12 refuses every pipeline while eframe makes the device's own.
    let (made, mut seen) = (Rc::new(Cell::new(0)), Vec::new());
    let ended = start(Backends::DX12, BOTH, counting(&made), |backends, troubles, creator| {
        seen.push(backends);
        if backends == Backends::DX12 {
            let device = stand_in_device();
            troubles.listen_to(&device);
            refused(&device);
        }
        (backends, make(creator))
    });
    assert_eq!(ended, Ok(Ok(())));
    assert_eq!(seen, [Backends::DX12, Backends::GL]);
    assert_eq!(made.get(), 1);
}

#[test]
fn with_both_backends_only_the_one_that_failed_is_left_out() {
    // DirectX 12 next to OpenGL (#316): the adapter picked was OpenGL's, so DirectX 12 is next.
    let (made, mut seen) = (Rc::new(Cell::new(0)), Vec::new());
    let ended = start(Backends::DX12 | Backends::GL, BOTH, counting(&made), |backends, troubles, creator| {
        seen.push(backends);
        if seen.len() == 1 {
            troubles.note("no");
            return (Backends::GL, make(creator));
        }
        (backends, make(creator))
    });
    assert_eq!(ended, Ok(Ok(())));
    assert_eq!(seen, [Backends::DX12 | Backends::GL, Backends::DX12]);
    assert_eq!(made.get(), 1);
}

#[test]
fn when_nothing_works_every_try_is_told_and_the_app_is_never_made() {
    let made = Rc::new(Cell::new(0));
    let ended = start(Backends::DX12, BOTH, counting(&made), |backends, _, _| (backends, Err(format!("no {backends:?}"))));
    let Err(NoWindow(said)) = ended else { panic!("no window could be made") };
    assert_eq!(said.len(), 2);
    assert_eq!(made.get(), 0);
    // No adapter for either: there is nothing else to try. One that says nothing ends as well.
    let ended = start(Backends::DX12 | Backends::GL, BOTH, counting(&made), |backends, _, _| (backends, Err("none".into())));
    assert_eq!(ended.unwrap_err().0.len(), 1);
    let ended = start(Backends::DX12, BOTH, counting(&made), |_, _, _| (Backends::empty(), Ok(())));
    assert_eq!(ended.unwrap_err().0.len(), 2);
}

#[test]
fn a_backend_the_owner_named_is_the_only_one_tried() {
    let (made, mut tries) = (Rc::new(Cell::new(0)), 0);
    let ended = start(Backends::GL, Backends::empty(), counting(&made), |backends, _, _| {
        tries += 1;
        (backends, Err("no".into()))
    });
    assert!(ended.is_err());
    assert_eq!(tries, 1);
}

#[test]
fn a_panic_before_the_window_is_a_window_that_cannot_be_drawn() {
    let (made, mut tries) = (Rc::new(Cell::new(0)), 0);
    let ended = start(Backends::DX12, BOTH, counting(&made), |_, _, _| {
        tries += 1;
        panic!("a driver")
    });
    assert!(ended.is_err());
    // The event loop may be half way through something: no second window on it.
    assert_eq!((tries, made.get()), (1, 0));
}

#[test]
fn how_a_window_ended_is_not_a_reason_for_another() {
    let (made, mut tries) = (Rc::new(Cell::new(0)), 0);
    let ended = start(Backends::DX12, BOTH, counting(&made), |backends, troubles, creator| {
        tries += 1;
        make(creator).unwrap();
        // An error of a frame, later: noted, and the window goes on.
        troubles.note("a frame");
        (backends, Err("closed".into()))
    });
    assert_eq!(ended, Ok(Err("closed".into())));
    assert_eq!((tries, made.get()), (1, 1));
}

#[test]
fn dx12_then_opengl_and_nothing_twice() {
    assert_eq!(next_backends(BOTH, Backends::empty()), Some(Backends::DX12));
    assert_eq!(next_backends(BOTH, Backends::DX12), Some(Backends::GL));
    assert_eq!(next_backends(BOTH, Backends::GL), Some(Backends::DX12));
    assert_eq!(next_backends(BOTH, Backends::DX12 | Backends::GL), None);
    // A backend that may not be tried isn't.
    assert_eq!(next_backends(Backends::DX12, Backends::DX12), None);
    assert_eq!(next_backends(Backends::empty(), Backends::GL), None);
}

#[test]
fn a_backend_kept_out_of_the_fallback_is_never_loaded() {
    let (made, mut seen) = (Rc::new(Cell::new(0)), Vec::new());
    let ended = start(Backends::DX12, Backends::DX12, counting(&made), |backends, _, _| {
        seen.push(backends);
        (backends, Err("no".into()))
    });
    assert!(ended.is_err());
    assert_eq!(seen, [Backends::DX12]);
}

#[test]
fn a_device_that_is_refused_rules_out_its_own_backend_alone() {
    let options = |enable: bool| {
        let mut options = NativeOptions::default();
        let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup else { panic!("eframe makes the device") };
        create.instance_descriptor.backends = Backends::NOOP | Backends::BROWSER_WEBGPU;
        create.instance_descriptor.backend_options.noop.enable = enable;
        create.device_descriptor = Arc::new(|adapter| {
            let mut wanted = eframe::wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() };
            wanted.required_limits.max_bind_groups = u32::MAX;
            wanted
        });
        options
    };
    let refused = open_device(&options(true), &Troubles::default()).map(|_| ()).unwrap_err();
    assert_eq!(refused.0, Backends::NOOP, "{}", refused.1);
    // No adapter at all: every backend asked for is done with.
    let none = open_device(&options(false), &Troubles::default()).map(|_| ()).unwrap_err();
    assert_eq!(none.0, Backends::NOOP | Backends::BROWSER_WEBGPU, "{}", none.1);
}

#[test]
fn a_device_lost_before_the_window_gives_way_to_the_other_backend() {
    // wgpu reports a lost device to its own callback alone, never as an error.
    let (made, mut seen) = (Rc::new(Cell::new(0)), Vec::new());
    let ended = start(Backends::DX12, BOTH, counting(&made), |backends, troubles, creator| {
        seen.push(backends);
        if backends == Backends::DX12 {
            troubles.lost(DeviceLostReason::Unknown, "a driver");
        }
        (backends, make(creator))
    });
    assert_eq!(ended, Ok(Ok(())));
    assert_eq!(seen, [Backends::DX12, Backends::GL]);
    assert_eq!(made.get(), 1);
}

#[test]
fn a_device_the_program_lets_go_of_is_no_trouble() {
    // (Without its queue a device that is let go of isn't told as lost.)
    let (device, _queue) = stand_in_device_and_queue();
    let troubles = Troubles::default();
    troubles.listen_to(&device);
    // (wgpu's stand-in can't be lost by itself; its callback, once called, is let go of, and with it
    // its share of `troubles`: so it was registered, and called.)
    let shares = Arc::strong_count(&troubles.0);
    device.destroy();
    let _ = device.poll(eframe::wgpu::PollType::Poll);
    assert_eq!(Arc::strong_count(&troubles.0), shares - 1);
    drop(device);
    assert_eq!(troubles.first(), None);
    troubles.lost(DeviceLostReason::Destroyed, "");
    assert_eq!(troubles.first(), None);
}

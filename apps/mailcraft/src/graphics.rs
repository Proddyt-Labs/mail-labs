// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Graphics configuration, applied before wgpu can initialize any driver: the device limits on
//! every platform, on Windows the instance's backends and DirectX 12 presentation, and on an Intel Mac the
//! indirect-call validation.
// The Windows and macOS choices are built (and tested) everywhere, but called on their system alone.
#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::sync::Arc;

use eframe::{
    NativeOptions,
    egui_wgpu::WgpuSetup,
    wgpu::{Backends, DeviceType, Dx12SwapchainKind, InstanceFlags, Limits},
};

/// The limits to ask the device for: the `wanted` ones, lowered to what the `adapter` offers
/// wherever it offers less.
///
/// One limit is not lowered but taken from the adapter: the largest texture, which is never
/// eframe's 8192 even when the chip offers more, because wgpu refuses a surface wider than it
/// ([`fit_limits`] on `max_texture_dimension_2d`, #2716). Reading the doc as an upper bound is
/// wrong for that field alone.
///
/// eframe asks for wgpu's defaults with 8192-pixel textures, and creating the device fails when
/// the graphics chip offers less, so the window never opened on a Raspberry Pi 5 (15 inter-stage
/// shader variables on Vulkan, 4096-pixel textures on OpenGL, #2069). egui draws within far less
/// than those defaults and reads the largest texture side from the device it got
/// (`max_texture_side`), as our pictures do, so a smaller chip only means smaller textures.
pub fn fit_limits(wanted: &Limits, adapter: &Limits) -> Limits {
    let mut limits = wanted.clone().or_worse_values_from(adapter);
    // Lowering is not the whole of fitting. eframe asks for 8192-pixel textures, which is less
    // than most graphics chips offer and less than a wide window needs: wgpu refuses to make a
    // surface larger than the device's `max_texture_dimension_2d`, so a 5120-wide display at 2×
    // scaling (a 10240-pixel surface) aborted the app on a chip that offers 32768 (#2716).
    // Asking for what the adapter offers costs nothing and asking for more is what fails, so the
    // largest texture is the adapter's, never eframe's default.
    limits.max_texture_dimension_2d = limits.max_texture_dimension_2d.max(adapter.max_texture_dimension_2d);
    limits
}

/// Makes the device eframe creates ask for no more than its adapter offers ([`fit_limits`]).
/// Applied after `choose` on Windows, whose probe judges adapters by what eframe wants.
pub fn fit_limits_to_adapter(options: &mut NativeOptions) {
    if let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
        let wanted = Arc::clone(&create.device_descriptor);
        create.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = wanted(adapter);
            descriptor.required_limits = fit_limits(&descriptor.required_limits, &adapter.limits());
            descriptor
        });
    }
}

/// Whether to leave wgpu's validation of indirect calls out of the instance: on a Mac with an Intel
/// processor (`macos`, `intel`), where Metal's shader compiler gives up on the compute shaders wgpu
/// makes for it on older graphics chips (#1485).
///
/// That validation (`InstanceFlags::VALIDATION_INDIRECT_CALL`) checks, for a draw or dispatch whose
/// arguments the GPU reads from a buffer (`draw_indirect`, `dispatch_workgroups_indirect` and
/// their kin), that the arguments are in range, by running a small compute shader of wgpu's over
/// them; without it, out-of-range arguments are undefined behaviour. wgpu compiles these shaders
/// while it makes the device. On a Mac mini of 2014 (macOS 12) the compile aborts, the device is
/// lost ("indirect-validation error: ComputePipeline(Internal) ... Parent device is lost"), and
/// eframe ends before any window opens.
///
/// Leaving it out costs nothing here: neither MailCraft nor egui (egui-wgpu, eframe) makes an
/// indirect draw or dispatch, so there is nothing for it to validate. Set
/// `WGPU_VALIDATION_INDIRECT_CALL=1` to turn it back on ([`configure_indirect_validation`]).
pub const fn skips_indirect_validation(macos: bool, intel: bool) -> bool {
    macos && intel
}

/// With `skip` ([`skips_indirect_validation`]), takes `VALIDATION_INDIRECT_CALL` out of the flags
/// of the wgpu instance eframe creates, then reads wgpu's environment variables again, so that
/// `WGPU_VALIDATION_INDIRECT_CALL` set to anything but `0` puts it back. The other flags stay.
pub fn configure_indirect_validation(options: &mut NativeOptions, skip: bool) {
    if !skip {
        return;
    }
    if let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
        let flags = &mut create.instance_descriptor.flags;
        flags.remove(InstanceFlags::VALIDATION_INDIRECT_CALL);
        *flags = flags.with_env();
    }
}

/// What the start-up probe learned about one DirectX 12 adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dx12Adapter {
    /// `Cpu` is WARP (Microsoft's software rasteriser): it works, but every frame is drawn on the
    /// processor, which makes the app lag on older machines (#316).
    pub device_type: DeviceType,
    /// Whether the adapter offers the limits eframe will ask for when it creates the device.
    pub meets_limits: bool,
    /// Whether it is an AMD GPU, whose OpenGL driver can end the program ([`choose_fallback`]).
    pub amd: bool,
}

/// AMD's PCI vendor id, as DirectX 12 gives it for a GPU.
const AMD: u32 = 0x1002;

/// The backends to initialize on Windows.
///
/// An explicit `backend_override` (normally `Backends::from_env()`, i.e. `WGPU_BACKEND`) always
/// wins. Otherwise DirectX 12 only, as long as `dx12_adapters` (what a DirectX 12-only probe found)
/// contains a usable hardware GPU. Without one, OpenGL is the way to the GPU: graphics chips whose
/// driver has no DirectX 12 support (Intel 4th generation on Windows 11, #316) still have an
/// OpenGL driver, and GL can't reach the AMD driver crash described in [`configure_backends`],
/// because an AMD GPU with a driver shows up as a DirectX 12 adapter and keeps us on DirectX 12,
/// also when it offers less than eframe wants (the device is asked for what it has, [`fit_limits`]).
/// When DirectX 12 offers only WARP, it stays enabled next to GL as a last resort for machines
/// without an OpenGL driver either (virtual machines): wgpu prefers any GPU over a software
/// adapter, so it's only picked when GL has nothing better.
pub fn choose_backends(backend_override: Option<Backends>, dx12_adapters: &[Dx12Adapter]) -> Backends {
    if let Some(backends) = backend_override {
        return backends;
    }
    let hardware = |a: &&Dx12Adapter| a.device_type != DeviceType::Cpu;
    if dx12_adapters.iter().filter(hardware).any(|a| a.meets_limits || a.amd) {
        Backends::DX12
    } else if !dx12_adapters.is_empty() && !dx12_adapters.iter().any(|a| hardware(&a)) {
        Backends::DX12 | Backends::GL
    } else {
        // No DirectX 12 adapter at all, or only GPUs that can't run the app: GL alone, so a
        // DirectX 12 GPU that would fail device creation isn't picked over the OpenGL one.
        Backends::GL
    }
}

/// The backends that may be tried when the chosen ones can't draw the window (`graphics_start`).
///
/// None besides an explicit `backend_override`. Not OpenGL with an AMD GPU in the computer: only
/// loading AMD's OpenGL driver can end the program, before any error handling
/// ([`configure_backends`]), and then the owner wouldn't even be told why there is no window.
pub fn choose_fallback(backend_override: Option<Backends>, dx12_adapters: &[Dx12Adapter]) -> Backends {
    if backend_override.is_some() {
        Backends::empty()
    } else if dx12_adapters.iter().any(|a| a.amd) {
        Backends::DX12
    } else {
        Backends::DX12 | Backends::GL
    }
}

/// Restricts the wgpu instance eframe creates to `backends`.
pub fn configure_backends(options: &mut NativeOptions, backends: Backends) {
    if let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
        // eframe's default includes GL. Creating that backend can crash inside AMD's
        // atio6axx.dll before adapter selection or any Rust error handling runs, so the
        // window never appears. Choosing an adapter afterwards is too late: only leaving GL
        // out of the instance avoids it. This matches the verified WGPU_BACKEND=dx12
        // workaround without mutating process environment variables.
        create.instance_descriptor.backends = backends;
    }
}

/// How DirectX 12 hands the window's frames to the desktop.
///
/// An explicit `presentation_override` (normally `Dx12SwapchainKind::from_env()`, i.e.
/// `WGPU_DX12_PRESENTATION_SYSTEM`) always wins. Otherwise through a DirectComposition visual over
/// the window, as browsers and the system's own programs present, so that the window can be
/// composed with premultiplied alpha ([`premultiplied_backbuffer`]).
///
/// Why: a swap chain made straight from the window is promoted by Windows to independent flip as
/// soon as the window fills the screen (maximized, the owner's usual way): it then takes a plane
/// of the display of its own, as a full-screen game does. NVIDIA's overlay watches the first
/// frames a program presents, and one presented that way makes it take the program for a game:
/// it puts up its "Alt+Z" notice and offers to record and stream MailCraft. Its own log
/// (`ShadowPlay\CaptureCore.log`) then says `game[1]` and `bIFlip = 1`; otherwise "Not a game".
pub fn choose_presentation(presentation_override: Option<Dx12SwapchainKind>) -> Dx12SwapchainKind {
    presentation_override.unwrap_or(Dx12SwapchainKind::DxgiFromVisual)
}

/// Whether the window's frames go to the desktop with premultiplied alpha: when DirectX 12 alone
/// draws (`backends`) and presents through DirectComposition.
///
/// A DirectComposition swap chain without alpha is still promoted to independent flip, only a
/// little later, and NVIDIA's overlay then catches it some of the time (two maximized starts in
/// six, against every one through the window's own swap chain). With premultiplied alpha the
/// desktop has to blend it itself, every frame, so it isn't promoted (no start in ten, three of
/// them with the window kept repainting through the overlay's first checks). The frames stay opaque: eframe's
/// clear colour is replaced by an opaque one (`App::clear_color` in `main.rs`) and the panels are
/// opaque, so nothing behind the window shows through. eframe gives the swap chain that alpha
/// when the window is marked transparent; on Windows winit does nothing more for it than an empty
/// blur-behind region (no layered window, clicks still reach it). Not when OpenGL is among the
/// backends (no usable DirectX 12 GPU): that path keeps the opaque window it has always had.
pub fn premultiplied_backbuffer(backends: Backends, presentation: Dx12SwapchainKind) -> bool {
    backends == Backends::DX12 && presentation == Dx12SwapchainKind::DxgiFromVisual
}

/// Makes the DirectX 12 surfaces of the wgpu instance eframe creates present through
/// `presentation`, with premultiplied alpha where [`premultiplied_backbuffer`] says so for
/// `backends`. It has no effect on the other backends.
pub fn configure_presentation(options: &mut NativeOptions, backends: Backends, presentation: Dx12SwapchainKind) {
    if let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
        create.instance_descriptor.backend_options.dx12.presentation_system = presentation;
    }
    if premultiplied_backbuffer(backends, presentation) {
        options.viewport.transparent = Some(true);
    }
}

/// Chooses the backends ([`choose_backends`]) and the DirectX 12 presentation
/// ([`choose_presentation`]) of the window `options` describes; `graphics_start` applies them.
/// Without a `backend_override` this first probes DirectX 12 with a short-lived instance of its
/// own, which is dropped before the real one is created.
#[cfg(target_os = "windows")]
pub fn choose(
    options: &NativeOptions,
    backend_override: Option<Backends>,
    presentation_override: Option<Dx12SwapchainKind>,
) -> crate::graphics_start::Drawing {
    let (backends, fallback) = match backend_override {
        Some(backends) => {
            log::info!("graphics: WGPU_BACKEND override, backends {backends:?}");
            (backends, choose_fallback(backend_override, &[]))
        }
        None => {
            let adapters = probe_dx12(options);
            let (backends, fallback) = (choose_backends(None, &adapters), choose_fallback(None, &adapters));
            log::info!("graphics: {} DirectX 12 adapter(s) {adapters:?}, backends {backends:?}, may fall back to {fallback:?}", adapters.len());
            (backends, fallback)
        }
    };
    let presentation = choose_presentation(presentation_override);
    let premultiplied = premultiplied_backbuffer(backends, presentation);
    log::info!("graphics: DirectX 12 presents through {presentation:?}, premultiplied alpha: {premultiplied}");
    crate::graphics_start::Drawing { backends, fallback, presentation }
}

/// Lists the DirectX 12 adapters, checking each against the limits eframe's device descriptor
/// will require. Empty when this build has no DirectX 12 backend.
#[cfg(target_os = "windows")]
fn probe_dx12(options: &NativeOptions) -> Vec<Dx12Adapter> {
    use eframe::wgpu::{Instance, InstanceDescriptor};
    // `Instance::new` panics when the build has no backend for the platform.
    if !Instance::enabled_backend_features().contains(Backends::DX12) {
        return Vec::new();
    }
    let WgpuSetup::CreateNew(create) = &options.wgpu_options.wgpu_setup else {
        return Vec::new();
    };
    let instance = Instance::new(InstanceDescriptor { backends: Backends::DX12, ..InstanceDescriptor::new_without_display_handle() });
    crate::block_on::block_on(instance.enumerate_adapters(Backends::DX12))
        .iter()
        .map(|adapter| {
            let info = adapter.get_info();
            let required = (create.device_descriptor)(adapter).required_limits;
            let meets_limits = required.check_limits(&adapter.limits());
            log::info!("graphics: DirectX 12 adapter {:?} ({:?}, driver {:?}), limits ok: {meets_limits}", info.name, info.device_type, info.driver);
            Dx12Adapter { device_type: info.device_type, meets_limits, amd: info.vendor == AMD }
        })
        .collect()
}

#[cfg(test)]
#[path = "graphics_tests.rs"]
mod graphics_tests;

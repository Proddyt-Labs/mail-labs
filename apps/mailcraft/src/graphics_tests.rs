// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The graphics instance eframe is given on Windows: its backends and its DirectX 12 presentation;
//! and the device limits asked for on every platform.

use super::*;

fn configured_backends(backends: Backends) -> Backends {
    let mut options = NativeOptions::default();
    configure_backends(&mut options, backends);
    let WgpuSetup::CreateNew(create) = options.wgpu_options.wgpu_setup else {
        panic!("default native options must create a wgpu instance");
    };
    create.instance_descriptor.backends
}

const fn adapter(device_type: DeviceType, meets_limits: bool) -> Dx12Adapter {
    Dx12Adapter { device_type, meets_limits, amd: false }
}

#[test]
fn windows_default_initializes_only_dx12() {
    // eframe's own default (PRIMARY | GL) would initialize OpenGL as well.
    let WgpuSetup::CreateNew(eframe_default) = NativeOptions::default().wgpu_options.wgpu_setup else {
        panic!("default native options must create a wgpu instance");
    };
    assert!(eframe_default.instance_descriptor.backends.contains(Backends::GL));
    let gpu = [adapter(DeviceType::IntegratedGpu, true)];
    assert_eq!(configured_backends(choose_backends(None, &gpu)), Backends::DX12);
}

#[test]
fn explicit_backend_override_is_preserved() {
    let warp_only = [adapter(DeviceType::Cpu, true)];
    for backends in [Backends::VULKAN, Backends::GL, Backends::DX12, Backends::VULKAN | Backends::DX12, Backends::empty()] {
        // Whatever the probe would have found, the override wins (the probe doesn't run then).
        assert_eq!(choose_backends(Some(backends), &[]), backends);
        assert_eq!(choose_backends(Some(backends), &warp_only), backends);
        assert_eq!(configured_backends(backends), backends);
    }
}

#[test]
fn gl_when_dx12_has_no_usable_gpu() {
    // #316: no DirectX 12 driver, so DirectX 12 offers only WARP (or nothing) and lags.
    let warp_only = [adapter(DeviceType::Cpu, true)];
    assert_eq!(choose_backends(None, &warp_only), Backends::GL | Backends::DX12);
    assert_eq!(choose_backends(None, &[]), Backends::GL);
    // A GPU that can't create eframe's device: GL alone, so it isn't picked over the GL one.
    let weak_gpu = [adapter(DeviceType::IntegratedGpu, false), adapter(DeviceType::Cpu, true)];
    assert_eq!(choose_backends(None, &weak_gpu), Backends::GL);
    // Unless it is AMD's, whose OpenGL driver is never loaded.
    let weak_amd = Dx12Adapter { amd: true, ..adapter(DeviceType::IntegratedGpu, false) };
    assert_eq!(choose_backends(None, &[weak_amd, adapter(DeviceType::Cpu, true)]), Backends::DX12);
    // Any usable GPU keeps DirectX 12 only, next to WARP or a weaker GPU.
    let mixed = [adapter(DeviceType::Cpu, true), adapter(DeviceType::IntegratedGpu, false), adapter(DeviceType::DiscreteGpu, true)];
    assert_eq!(choose_backends(None, &mixed), Backends::DX12);
}

#[test]
fn a_fallback_never_loads_amds_opengl_driver() {
    let gpu = adapter(DeviceType::DiscreteGpu, true);
    let amd = Dx12Adapter { amd: true, ..gpu };
    let both = Backends::DX12 | Backends::GL;
    assert_eq!(choose_fallback(None, &[gpu]), both);
    assert_eq!(choose_fallback(None, &[]), both);
    // Also when it isn't the GPU that draws: OpenGL would load its driver all the same.
    assert_eq!(choose_fallback(None, &[amd]), Backends::DX12);
    assert_eq!(choose_fallback(None, &[gpu, amd]), Backends::DX12);
    // What the owner named is all there is.
    assert_eq!(choose_fallback(Some(Backends::GL), &[]), Backends::empty());
}

fn configured(backends: Backends, presentation: Dx12SwapchainKind) -> (Dx12SwapchainKind, Option<bool>, Backends) {
    let mut options = NativeOptions::default();
    configure_backends(&mut options, backends);
    configure_presentation(&mut options, backends, presentation);
    let transparent = options.viewport.transparent;
    let WgpuSetup::CreateNew(create) = options.wgpu_options.wgpu_setup else {
        panic!("default native options must create a wgpu instance");
    };
    (create.instance_descriptor.backend_options.dx12.presentation_system, transparent, create.instance_descriptor.backends)
}

#[test]
fn dx12_presents_through_directcomposition_with_premultiplied_alpha_by_default() {
    // A swap chain made from the window is promoted to independent flip once the window is
    // maximized, and NVIDIA's overlay then takes MailCraft for a full-screen game; so is one made
    // through DirectComposition without alpha, some of the time.
    let presentation = choose_presentation(None);
    assert_eq!(presentation, Dx12SwapchainKind::DxgiFromVisual);
    assert!(premultiplied_backbuffer(Backends::DX12, presentation));
    // eframe gives the swap chain premultiplied alpha for a transparent window.
    assert_eq!(configured(Backends::DX12, presentation), (Dx12SwapchainKind::DxgiFromVisual, Some(true), Backends::DX12));
}

#[test]
fn explicit_presentation_override_is_preserved() {
    // `WGPU_DX12_PRESENTATION_SYSTEM=hwnd` gives the window's own swap chain back (RenderDoc can
    // capture only that one), opaque as it always was: it can't take alpha.
    assert_eq!(choose_presentation(Some(Dx12SwapchainKind::DxgiFromHwnd)), Dx12SwapchainKind::DxgiFromHwnd);
    assert_eq!(choose_presentation(Some(Dx12SwapchainKind::DxgiFromVisual)), Dx12SwapchainKind::DxgiFromVisual);
    assert!(!premultiplied_backbuffer(Backends::DX12, Dx12SwapchainKind::DxgiFromHwnd));
    assert_eq!(configured(Backends::DX12, Dx12SwapchainKind::DxgiFromHwnd), (Dx12SwapchainKind::DxgiFromHwnd, None, Backends::DX12));
}

#[test]
fn opengl_keeps_an_opaque_window() {
    // #316's machines draw with OpenGL (next to WARP or alone): nothing changes for them, and an
    // override that brings in another backend leaves the window opaque too.
    for backends in [Backends::GL, Backends::GL | Backends::DX12, Backends::VULKAN, Backends::VULKAN | Backends::DX12] {
        assert!(!premultiplied_backbuffer(backends, Dx12SwapchainKind::DxgiFromVisual), "{backends:?}");
        let (_, transparent, configured_backends) = configured(backends, Dx12SwapchainKind::DxgiFromVisual);
        assert_eq!(transparent, None, "{backends:?}");
        assert_eq!(configured_backends, backends);
    }
}

#[test]
fn the_clear_colour_is_opaque() {
    // With premultiplied alpha a see-through clear colour would show what is behind the window
    // wherever nothing is drawn.
    assert_eq!(crate::CLEAR_COLOR.a(), 255);
    assert_eq!(crate::CLEAR_COLOR.to_normalized_gamma_f32()[3], 1.0);
}

/// What eframe asks a device for on Vulkan, Metal and DirectX 12.
fn eframe_wanted() -> Limits {
    Limits { max_texture_dimension_2d: 8192, ..Limits::default() }
}

#[test]
fn a_smaller_gpu_gets_a_device_within_what_it_offers() {
    // A Raspberry Pi 5: V3D offers 15 inter-stage variables on Vulkan and 4096-pixel textures on
    // OpenGL; eframe asked for 16 and 8192, and the window never opened (#2069).
    let pi = Limits { max_inter_stage_shader_variables: 15, max_texture_dimension_2d: 4096, ..Limits::default() };
    assert!(!eframe_wanted().check_limits(&pi));
    let fitted = fit_limits(&eframe_wanted(), &pi);
    assert!(fitted.check_limits(&pi));
    assert_eq!(fitted.max_inter_stage_shader_variables, 15);
    assert_eq!(fitted.max_texture_dimension_2d, 4096);
    // What the chip does offer is still asked for as before.
    assert_eq!(fitted.max_bind_groups, eframe_wanted().max_bind_groups);
    // The OpenGL ES baseline, smaller still in places, fits as well.
    let gles = Limits::downlevel_webgl2_defaults();
    assert!(fit_limits(&eframe_wanted(), &gles).check_limits(&gles));
}

#[test]
fn a_larger_gpu_gets_what_eframe_asks_for() {
    let big = Limits { max_texture_dimension_2d: 16_384, max_inter_stage_shader_variables: 28, ..Limits::default() };
    // Everything eframe asks for, except the largest texture: that is the adapter's, because a
    // surface wider than the device's `max_texture_dimension_2d` is refused (#2716).
    let expected = Limits { max_texture_dimension_2d: 16_384, ..eframe_wanted() };
    assert_eq!(fit_limits(&eframe_wanted(), &big), expected);
    assert_eq!(fit_limits(&eframe_wanted(), &eframe_wanted()), eframe_wanted());
}

#[test]
fn a_5k_window_can_be_a_surface_on_a_chip_that_offers_large_textures() {
    // A 5120-wide display at 2× scaling asks for a 10240-pixel surface, which aborted the app
    // when the device had been created with eframe's 8192 (#2716).
    let adapter = Limits { max_texture_dimension_2d: 32_768, ..Limits::default() };
    let fitted = fit_limits(&eframe_wanted(), &adapter);
    assert_eq!(fitted.max_texture_dimension_2d, 32_768);
    assert!(10_240 <= fitted.max_texture_dimension_2d);
    // A chip that offers less than the surface needs keeps what it offers and is refused no
    // earlier than it was before: never more than the adapter allows.
    let small = Limits { max_texture_dimension_2d: 4_096, ..Limits::default() };
    assert_eq!(fit_limits(&eframe_wanted(), &small).max_texture_dimension_2d, 4_096);
}

fn flags_after(skip: bool, base: InstanceFlags) -> InstanceFlags {
    let mut options = NativeOptions::default();
    let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup else {
        panic!("default native options must create a wgpu instance");
    };
    create.instance_descriptor.flags = base;
    configure_indirect_validation(&mut options, skip);
    let WgpuSetup::CreateNew(create) = options.wgpu_options.wgpu_setup else { panic!("still a new instance") };
    create.instance_descriptor.flags
}

#[test]
fn only_an_intel_mac_skips_indirect_validation() {
    // #1485: Metal's compiler gives up on the validation shaders on an older Intel GPU.
    assert!(skips_indirect_validation(true, true));
    assert!(!skips_indirect_validation(true, false)); // Apple silicon
    assert!(!skips_indirect_validation(false, true)); // Windows, Linux, BSD on x86_64
    assert!(!skips_indirect_validation(false, false));
}

#[test]
fn skipping_clears_only_the_indirect_validation_flag() {
    let base = InstanceFlags::debugging() | InstanceFlags::VALIDATION_INDIRECT_CALL;
    let flags = flags_after(true, base);
    // (With what wgpu's own variables say, where the tests run with any set.)
    assert_eq!(flags, (base - InstanceFlags::VALIDATION_INDIRECT_CALL).with_env());
}

#[test]
fn not_skipping_leaves_the_flags_alone() {
    let base = InstanceFlags::debugging();
    assert_eq!(flags_after(false, base), base);
}

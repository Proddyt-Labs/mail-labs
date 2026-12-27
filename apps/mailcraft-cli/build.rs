// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Windows only: libraries come from System32 alone, never from the program's own folder, as in
//! `apps/mailcraft/build.rs`: a linker flag for what it imports, and the manifest for what is
//! loaded while it runs. A missing resource compiler is a warning, unless
//! `MAILCRAFT_REQUIRE_WINRES=1` turns it into an error (for release builds).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../packaging/windows/mailcraft.manifest");
    println!("cargo:rerun-if-env-changed=MAILCRAFT_REQUIRE_WINRES");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // LOAD_LIBRARY_SEARCH_SYSTEM32
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    let mut res = winresource::WindowsResource::new();
    res.set_manifest_file("../../packaging/windows/mailcraft.manifest");
    if let Err(e) = res.compile() {
        if std::env::var_os("MAILCRAFT_REQUIRE_WINRES").is_some() {
            eprintln!("embedding the Windows manifest failed: {e}");
            std::process::exit(1);
        }
        println!("cargo:warning=mailcraft-cli.exe built without its manifest: {e}");
    }
}

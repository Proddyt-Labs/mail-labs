// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Windows package keeps nothing advertised (#1875): an advertised shortcut, class or file
//! type points into the product's own folder under `C:\Windows\Installer`, which goes with each
//! upgrade (a new product code), so a taskbar pin made from it breaks at every update. The package
//! is read as text here (it can only be built on Windows; `windows-smoke` checks the result).

/// The package without its XML comments, which talk about what is not there.
fn wxs() -> String {
    let mut text = include_str!("../../packaging/windows/mailcraft.wxs").to_string();
    while let Some(start) = text.find("<!--") {
        let end = text[start..].find("-->").map_or(text.len(), |n| start + n + 3);
        text.replace_range(start..end, "");
    }
    text
}

/// The element that starts at `from`, up to the end of its tag.
fn tag(text: &str, from: usize) -> &str {
    let rest = &text[from..];
    &rest[..rest.find('>').map_or(rest.len(), |n| n + 1)]
}

#[test]
fn nothing_in_the_package_is_advertised() {
    let wxs = wxs();
    assert!(!wxs.contains(r#"Advertise="yes""#));
    for element in ["<Class ", "<Extension ", "<Verb ", "<MIME ", "<AppId "] {
        assert!(!wxs.contains(element), "{element} is advertised unless it says otherwise");
    }
    // A ProgId nested in no Class is written to the registry, with the program's own path.
    assert!(wxs.matches("<ProgId ").count() >= 1);
}

#[test]
fn the_start_menu_shortcut_is_the_program_itself_and_keeps_its_app_id() {
    let wxs = wxs();
    assert_eq!(wxs.matches("<Shortcut ").count(), 1, "one shortcut");
    let at = wxs.find("<Shortcut ").unwrap();
    let shortcut = tag(&wxs, at);
    assert!(shortcut.contains(r#"Advertise="no""#), "{shortcut}");
    assert!(shortcut.contains(r#"Target="[#MailcraftExe]""#), "{shortcut}");
    assert!(shortcut.contains(r#"Directory="ProgramMenuFolder""#), "{shortcut}");
    // An icon from the package is kept under the product code's folder as well; the program's own is used.
    assert!(!shortcut.contains("Icon"), "{shortcut}");
    // Notifications are known by this AppUserModelID (apps/mailcraft/src/alerts.rs).
    let end = wxs[at..].find("</Shortcut>").unwrap() + at;
    let inside = &wxs[at..end];
    assert!(inside.contains(r#"Key="System.AppUserModel.ID" Value="MailCraft.MailCraft""#), "{inside}");
    // Its component has a per-user registry value as its key path, as a shortcut that is not
    // advertised needs (ICE43), and nothing else in it that is per machine (ICE57).
    let start = wxs[..at].rfind("<Component ").unwrap();
    let component = &wxs[start..wxs[at..].find("</Component>").unwrap() + at];
    assert!(component.contains(r#"Root="HKCU""#) && component.contains(r#"KeyPath="yes""#), "{component}");
    assert!(!component.contains("<File ") && !component.contains(r#"Root="HKLM""#), "{component}");
}

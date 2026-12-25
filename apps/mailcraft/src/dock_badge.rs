// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The number on MailCraft's icon in the macOS Dock (#2859): the unread mail in the Inboxes of
//! the owner's server accounts, the tray dot's count (`tray::unread_inbox_count`), gone at zero
//! or when File › Options › General › Show the unread count on the Dock icon is off.
//!
//! AppKit is told only when the number changes, never on each frame.

/// What the Dock shows for `count` unread messages: nothing at zero.
pub fn label(count: usize) -> Option<String> {
    (count > 0).then(|| count.to_string())
}

/// The label last given to the Dock, so that an unchanged one isn't given again.
#[derive(Default)]
pub struct DockBadge {
    /// `None` until the first frame; then what the Dock shows.
    shown: Option<Option<String>>,
}

impl DockBadge {
    /// `count` is `None` when the option is off: the badge is taken away.
    pub fn update(&mut self, count: Option<usize>) {
        if let Some(want) = self.change(count)
            && show(want.as_deref())
        {
            self.shown = Some(want);
        }
    }

    /// The label to give the Dock for `count`, when it isn't the one it shows already.
    fn change(&self, count: Option<usize>) -> Option<Option<String>> {
        let want = count.and_then(label);
        (self.shown.as_ref() != Some(&want)).then_some(want)
    }
}

/// Puts `label` on the application's Dock tile (none: no badge). False off the main thread,
/// where AppKit can't be reached, so the next frame tries again.
#[cfg(all(target_os = "macos", not(test)))]
fn show(label: Option<&str>) -> bool {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return false };
    let label = label.map(objc2_foundation::NSString::from_str);
    objc2_app_kit::NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel(label.as_deref());
    true
}

#[cfg(any(not(target_os = "macos"), test))]
fn show(_: Option<&str>) -> bool {
    true
}

#[cfg(test)]
#[path = "dock_badge_tests.rs"]
mod tests;

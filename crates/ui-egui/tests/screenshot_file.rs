// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A screenshot asked for without a `path` is the owner's alone: never at a fixed name in the
//! shared temp folder, never readable by others, never written through a link left there.

use mailcraft_ui_egui::control::{save_screenshot_in, write_private_screenshot};
use mailcraft_ui_egui::own_temp::TempPlace;

fn image() -> egui::ColorImage {
    egui::ColorImage::new([3, 2], vec![egui::Color32::from_rgb(10, 20, 30); 6])
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

#[test]
fn a_screenshot_without_a_path_is_a_private_png_in_a_folder_of_its_own() {
    // (A temporary folder of the test's own, in place of the system's.)
    let temp = tempfile::tempdir().unwrap();
    let place = TempPlace::at(temp.path());
    let v = save_screenshot_in(&place, &image(), None);
    assert_eq!(v["ok"], serde_json::json!(true), "{v}");
    assert_eq!((v["result"]["width"].as_u64(), v["result"]["height"].as_u64()), (Some(3), Some(2)));
    let path = std::path::PathBuf::from(v["result"]["path"].as_str().unwrap());
    // Not the old fixed name, and not straight in the shared folder.
    assert_ne!(path, temp.path().join("mailcraft-screenshot.png"));
    let dir = path.parent().unwrap().to_path_buf();
    assert_eq!(dir.parent(), Some(temp.path()));
    assert!(dir.file_name().unwrap().to_str().unwrap().starts_with("mailcraft-screenshot-"));
    // The owner still gets a readable PNG at the path the answer gives.
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(PNG));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir), 0o700);
        assert!(std::fs::symlink_metadata(&dir).unwrap().file_type().is_dir());
    }
    // A second one never reuses the first's place.
    let w = save_screenshot_in(&place, &image(), None);
    let second = std::path::PathBuf::from(w["result"]["path"].as_str().unwrap());
    assert_ne!(second.parent(), path.parent());
    assert!(path.exists(), "the first stays for whoever asked for it");
}

#[cfg(unix)]
#[test]
fn a_link_left_at_the_old_name_is_never_written_through() {
    let temp = tempfile::tempdir().unwrap();
    let owner = tempfile::tempdir().unwrap();
    let target = owner.path().join("owner-file.txt");
    std::fs::write(&target, b"owner data").unwrap();
    let planted = temp.path().join("mailcraft-screenshot.png");
    std::os::unix::fs::symlink(&target, &planted).unwrap();

    let path = write_private_screenshot(&TempPlace::at(temp.path()), PNG).unwrap();
    assert_ne!(path, planted);
    assert_eq!(std::fs::read(&target).unwrap(), b"owner data");
    assert!(std::fs::symlink_metadata(&planted).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(&path).unwrap(), PNG);
    assert_eq!(path.parent().and_then(|d| d.parent()), Some(temp.path()));
}

#[cfg(unix)]
#[test]
fn the_screenshot_is_private_whatever_the_umask_lets_others_read() {
    use std::os::unix::fs::PermissionsExt as _;
    // A shared folder everyone writes to, as `/tmp` is.
    let temp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o1777)).unwrap();
    let path = write_private_screenshot(&TempPlace::at(temp.path()), PNG).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode();
    assert_eq!(mode(&path) & 0o077, 0, "nobody else reads the picture");
    assert_eq!(mode(path.parent().unwrap()) & 0o077, 0, "nobody else opens its folder");
}

#[test]
fn a_temp_folder_that_cant_be_written_is_an_error_not_a_crash() {
    let missing = tempfile::tempdir().unwrap().path().join("gone");
    let e = write_private_screenshot(&TempPlace::at(&missing), PNG).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn a_screenshot_given_a_path_still_goes_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shot.png");
    let v = save_screenshot_in(&TempPlace::at(&dir.path().join("gone")), &image(), path.to_str());
    assert_eq!(v["ok"], serde_json::json!(true), "{v}");
    assert_eq!(v["result"]["path"].as_str(), path.to_str());
    assert!(std::fs::read(&path).unwrap().starts_with(PNG));
}

/// One a day old goes when the next is taken; a newer one, a link and what only looks like one stay.
#[cfg(unix)]
#[test]
fn a_screenshot_of_a_day_ago_goes_when_the_next_is_taken() {
    let temp = tempfile::tempdir().unwrap();
    let place = TempPlace::at(temp.path());
    let day_old = |folder: &std::path::Path| {
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
        std::fs::File::open(folder).unwrap().set_modified(then).unwrap();
    };
    let old = write_private_screenshot(&place, PNG).unwrap();
    day_old(old.parent().unwrap());
    let recent = write_private_screenshot(&place, PNG).unwrap();
    assert!(!old.parent().unwrap().exists());

    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("letter.txt"), b"owner data").unwrap();
    day_old(elsewhere.path());
    let link = temp.path().join("mailcraft-screenshot-aaaaaaaaaaaaaaaa");
    std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
    let look_alike = temp.path().join("mailcraft-screenshot-for-the-manual");
    std::fs::create_dir(&look_alike).unwrap();
    day_old(&look_alike);

    write_private_screenshot(&place, PNG).unwrap();
    assert!(recent.exists());
    assert!(look_alike.is_dir());
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(elsewhere.path().join("letter.txt")).unwrap(), b"owner data");
}

/// The file an earlier version wrote at the same name each time goes too, once it is a day old: a
/// plain file of this user's, never what a link there leads to.
#[cfg(unix)]
#[test]
fn the_screenshot_an_earlier_version_left_goes() {
    use mailcraft_ui_egui::control::sweep_screenshots_in;
    let (temp, owner) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let place = TempPlace::at(temp.path());
    let left = temp.path().join("mailcraft-screenshot.png");
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
    std::fs::write(&left, PNG).unwrap();
    sweep_screenshots_in(&place);
    assert!(left.exists(), "one of today may be a script's");
    std::fs::File::options().write(true).open(&left).unwrap().set_modified(then).unwrap();
    sweep_screenshots_in(&place);
    assert!(!left.exists());
    let target = owner.path().join("owner-file.png");
    std::fs::write(&target, PNG).unwrap();
    std::fs::File::options().write(true).open(&target).unwrap().set_modified(then).unwrap();
    std::os::unix::fs::symlink(&target, &left).unwrap();
    sweep_screenshots_in(&place);
    assert!(target.exists() && std::fs::symlink_metadata(&left).is_ok());
}

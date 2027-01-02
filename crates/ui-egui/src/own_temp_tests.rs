// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Private folders in the temporary folder, and the sweep of old ones. Every test has a temporary
//! folder of its own in place of the system's.

use std::time::{Duration, SystemTime};

use super::own_temp::{TempPlace, is_made, this_user};

const PREFIX: &str = "mailcraft-test-";

fn ours(name: &str) -> bool {
    is_made(name, PREFIX)
}

fn tomorrow() -> SystemTime {
    SystemTime::now() + Duration::from_secs(25 * 60 * 60)
}

#[test]
fn a_folder_is_new_each_time_and_nobody_elses() {
    let temp = tempfile::tempdir().unwrap();
    let place = TempPlace::at(temp.path());
    let (a, b) = (place.folder(PREFIX).unwrap(), place.folder(PREFIX).unwrap());
    assert_ne!(a.path(), b.path());
    for made in [&a, &b] {
        assert_eq!(made.path().parent(), Some(temp.path()));
        assert!(ours(made.path().file_name().unwrap().to_str().unwrap()), "the sweep knows it again: {:?}", made.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::symlink_metadata(made.path()).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }
}

#[test]
fn only_a_name_the_program_gives_is_its_own() {
    assert!(ours("mailcraft-test-0123456789abCDEF"));
    for other in [
        "mailcraft-test-",
        "mailcraft-test-notes",
        "mailcraft-test-0123456789abCDE",
        "mailcraft-test-0123456789abCDEF0",
        "mailcraft-test-0123456789abCD.F",
        "mailcraft-test-0123456789abCDé",
        "my-mailcraft-test-0123456789abCDEF",
        "Mailcraft-test-0123456789abCDEF",
    ] {
        assert!(!ours(other), "{other}");
    }
}

#[test]
fn the_sweep_takes_an_old_folder_and_leaves_a_new_one_and_what_only_looks_like_one() {
    let temp = tempfile::tempdir().unwrap();
    let place = TempPlace::at(temp.path());
    let left = place.folder(PREFIX).unwrap().keep();
    std::fs::write(left.join("shot.png"), b"picture").unwrap();
    let look_alike = temp.path().join("mailcraft-test-notes");
    std::fs::create_dir(&look_alike).unwrap();
    // A file, by a name that is one of ours.
    let file = temp.path().join("mailcraft-test-aaaaaaaaaaaaaaaa");
    std::fs::write(&file, b"someone's").unwrap();

    place.sweep_as(ours, SystemTime::now(), this_user());
    assert!(left.join("shot.png").exists(), "a running copy may still be using it");
    // (A clock set back since: not old.)
    place.sweep_as(ours, SystemTime::UNIX_EPOCH, this_user());
    assert!(left.join("shot.png").exists());

    place.sweep_as(ours, tomorrow(), this_user());
    assert!(!left.exists());
    assert!(look_alike.is_dir());
    assert_eq!(std::fs::read(&file).unwrap(), b"someone's");
}

#[cfg(unix)]
#[test]
fn the_sweep_leaves_a_link_and_someone_elses_folder() {
    let temp = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let kept = elsewhere.path().join("letter.txt");
    std::fs::write(&kept, b"owner data").unwrap();
    let link = temp.path().join("mailcraft-test-bbbbbbbbbbbbbbbb");
    std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
    let place = TempPlace::at(temp.path());
    let folder = place.folder(PREFIX).unwrap().keep();
    // A link in a folder of ours goes with it; what it leads to stays.
    std::os::unix::fs::symlink(elsewhere.path(), folder.join("inside")).unwrap();

    // To any other user, the folder is someone else's.
    let other = this_user().map(|id| id.wrapping_add(1));
    place.sweep_as(ours, tomorrow(), other);
    assert!(folder.exists(), "someone else's folder is left alone");

    place.sweep_as(ours, tomorrow(), this_user());
    assert!(!folder.exists());
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link is left alone");
    assert_eq!(std::fs::read(&kept).unwrap(), b"owner data");
}

#[test]
fn a_temporary_folder_that_is_gone_is_an_error_and_nothing_to_sweep() {
    let gone = tempfile::tempdir().unwrap().path().join("gone");
    let place = TempPlace::at(&gone);
    assert_eq!(place.folder(PREFIX).unwrap_err().kind(), std::io::ErrorKind::NotFound);
    place.sweep(ours);
}

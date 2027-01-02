// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What is tidied away before a download: an older release's file, in the folder of downloads itself.

use super::*;

#[test]
fn only_an_older_releases_file_goes_and_only_from_the_folder_itself() {
    let dir = std::env::temp_dir().join(format!("mailcraft-update-tidy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let own = dir.join("updates");
    fs::create_dir_all(&own).unwrap();
    for name in ["mailcraft-9.9.7-linux-x86_64.AppImage", "mailcraft-9.9.8-linux-x86_64.AppImage.part", "letter.txt"] {
        fs::write(own.join(name), b"x").unwrap();
    }
    #[cfg(unix)]
    {
        let link = dir.join("link");
        std::os::unix::fs::symlink(&own, &link).unwrap();
        tidy(&link, &[]);
        assert_eq!(fs::read_dir(&own).unwrap().count(), 3);
    }
    tidy(&own, &[own.join("mailcraft-9.9.7-linux-x86_64.AppImage").as_path()]);
    let mut left: Vec<_> = fs::read_dir(&own).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["letter.txt", "mailcraft-9.9.7-linux-x86_64.AppImage"]);
    let _ = fs::remove_dir_all(&dir);
}

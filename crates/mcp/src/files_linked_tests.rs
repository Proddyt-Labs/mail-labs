// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent saves stays in the folder the owner named, whatever takes a folder's place while
//! the command runs.

use super::*;

#[test]
fn a_folder_that_becomes_a_link_while_the_command_runs_is_not_followed() {
    let base = std::env::temp_dir().join(format!("mailcraft-mcp-files-swapped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("files/sub")).unwrap();
    std::fs::create_dir_all(base.join("outside")).unwrap();
    let files = FilesDir::new(&base.join("files")).unwrap();
    let target = files.target("sub/saved.eml", "eml").unwrap();
    std::fs::rename(base.join("files/sub"), base.join("files/old")).unwrap();
    std::os::unix::fs::symlink(base.join("outside"), base.join("files/sub")).unwrap();
    assert!(files.write(&target, b"x").is_err());
    assert!(!base.join("outside/saved.eml").exists());
    // Once the folder is back, so is the place.
    std::fs::remove_file(base.join("files/sub")).unwrap();
    std::fs::rename(base.join("files/old"), base.join("files/sub")).unwrap();
    files.write(&target, b"x").unwrap();
    assert_eq!(std::fs::read(base.join("files/sub/saved.eml")).unwrap(), b"x");
    let _ = std::fs::remove_dir_all(&base);
}

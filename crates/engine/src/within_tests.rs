// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files opened inside one folder stay inside it, whatever takes a folder's place after the path was
//! looked at.

use std::io::{ErrorKind, Read as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::mark::write_new_within;
use crate::within::Folder;

/// Takes the test's folder away at its end.
struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `files/sub/deep` with a file in it, and `outside/deep` beside `files` with one of the same name.
fn place() -> (Gone, PathBuf, Folder) {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("mailcraft-within-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.canonicalize().unwrap();
    for (folder, text) in [("files/sub/deep", "inside"), ("outside/deep", "outside")] {
        std::fs::create_dir_all(base.join(folder)).unwrap();
        std::fs::write(base.join(folder).join("note.txt"), text).unwrap();
    }
    let folder = Folder::open(&base.join("files")).unwrap();
    (Gone(base.clone()), base, folder)
}

fn text(folder: &Folder, real: &std::path::Path) -> std::io::Result<String> {
    let mut text = String::new();
    folder.read(real)?.read_to_string(&mut text).map(|_| text)
}

#[cfg(unix)]
#[test]
fn files_in_the_folder_are_read_and_written_new() {
    let (_dir, _, folder) = place();
    let deep = folder.path().join("sub").join("deep");
    assert_eq!(text(&folder, &deep.join("note.txt")).unwrap(), "inside");
    write_new_within(&folder, &deep.join("new.eml"), b"new").unwrap();
    assert_eq!(std::fs::read(deep.join("new.eml")).unwrap(), b"new");
    write_new_within(&folder, &folder.path().join("top.eml"), b"top").unwrap();
    let again = write_new_within(&folder, &deep.join("new.eml"), b"over").unwrap_err();
    assert_eq!(again.kind(), ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(deep.join("new.eml")).unwrap(), b"new");
    assert!(folder.read(&deep).is_err(), "a folder is no file");
}

#[test]
fn a_path_that_is_not_in_the_folder_names_nothing() {
    let (_dir, base, folder) = place();
    let up = folder.path().join("sub").join("..").join("..").join("outside").join("x.eml");
    for path in [base.join("outside/x.eml"), up, folder.path().to_path_buf(), PathBuf::from("x.eml"), PathBuf::new()] {
        assert!(write_new_within(&folder, &path, b"x").is_err(), "{}", path.display());
        assert!(folder.read(&path).is_err(), "{}", path.display());
    }
    assert!(!base.join("outside/x.eml").exists());
}

/// Each folder on the way, and the folder itself, replaced by a link once the path is known.
#[cfg(unix)]
#[test]
fn a_link_put_in_a_folders_place_is_not_followed() {
    use std::os::unix::fs::symlink;
    for (swapped, to) in [("files/sub", "outside"), ("files/sub/deep", "outside/deep")] {
        let (_dir, base, folder) = place();
        let deep = folder.path().join("sub").join("deep");
        std::fs::rename(base.join(swapped), base.join("old")).unwrap();
        symlink(base.join(to), base.join(swapped)).unwrap();
        assert!(deep.join("note.txt").exists(), "the path leads outside now");
        assert!(text(&folder, &deep.join("note.txt")).is_err(), "{swapped}");
        assert!(write_new_within(&folder, &deep.join("new.eml"), b"x").is_err(), "{swapped}");
        assert!(!base.join("outside/deep/new.eml").exists(), "{swapped}");
    }
    // The folder itself: it is the one that was named, wherever its name leads.
    let (_dir, base, folder) = place();
    let sub = folder.path().join("sub");
    std::fs::rename(base.join("files"), base.join("old")).unwrap();
    std::fs::create_dir(base.join("outside/sub")).unwrap();
    symlink(base.join("outside"), base.join("files")).unwrap();
    write_new_within(&folder, &sub.join("new.eml"), b"x").unwrap();
    assert!(!base.join("outside/sub/new.eml").exists());
    assert!(base.join("old/sub/new.eml").exists());
    // A link, or a pipe, where the file was.
    let (_dir, base, folder) = place();
    let note = folder.path().join("sub").join("deep").join("note.txt");
    std::fs::remove_file(&note).unwrap();
    symlink(base.join("outside/deep/note.txt"), &note).unwrap();
    assert!(text(&folder, &note).is_err());
    assert_eq!(write_new_within(&folder, &note, b"x").unwrap_err().kind(), ErrorKind::AlreadyExists);
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::within::held_name;
    use std::path::Path;

    /// Makes the folder `$args[0]` a junction to `$args[1]` where it is, without taking it away first.
    const IN_PLACE: &str = r#"
Add-Type -TypeDefinition @'
using System; using System.ComponentModel; using System.IO; using System.Runtime.InteropServices; using System.Text;
using Microsoft.Win32.SafeHandles;
public static class InPlace {
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern SafeFileHandle CreateFileW(string n, uint access, uint share, IntPtr s, uint how, uint flags, IntPtr t);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool DeviceIoControl(SafeFileHandle h, uint code, byte[] i, int ni, IntPtr o, int no, out int got, IntPtr l);
  public static int Make(string folder, string to) {
    byte[] sub = Encoding.Unicode.GetBytes("\\??\\" + to), shown = Encoding.Unicode.GetBytes(to);
    var m = new MemoryStream(); var w = new BinaryWriter(m);
    w.Write(0xA0000003u); w.Write((ushort)(8 + sub.Length + 2 + shown.Length + 2)); w.Write((ushort)0);
    w.Write((ushort)0); w.Write((ushort)sub.Length); w.Write((ushort)(sub.Length + 2)); w.Write((ushort)shown.Length);
    w.Write(sub); w.Write((ushort)0); w.Write(shown); w.Write((ushort)0);
    byte[] all = m.ToArray(); int got;
    using (var h = CreateFileW(folder, 0x100, 7, IntPtr.Zero, 3, 0x02200000, IntPtr.Zero)) {
      if (h.IsInvalid) return Marshal.GetLastWin32Error();
      return DeviceIoControl(h, 0x900A4, all, all.Length, IntPtr.Zero, 0, out got, IntPtr.Zero) ? 0 : Marshal.GetLastWin32Error();
    }
  }
}
'@
exit [InPlace]::Make($args[0], $args[1])
"#;

    /// What Windows says to making `folder` a junction to `to` in place: 0 when it does.
    fn in_place(base: &Path, folder: &Path, to: &Path) -> i32 {
        let script = base.join("in-place.ps1");
        std::fs::write(&script, IN_PLACE).unwrap();
        let plain = |p: &Path| p.to_str().unwrap().trim_start_matches(r"\\?\").to_string();
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &plain(&script), &plain(folder), &plain(to)])
            .output()
            .unwrap();
        out.status.code().unwrap_or_else(|| panic!("{out:?}"))
    }

    #[test]
    fn only_files_directly_in_the_folder_are_used() {
        let (_dir, base, folder) = place();
        let (top, deep) = (folder.path().join("top.eml"), folder.path().join("sub").join("deep"));
        write_new_within(&folder, &top, b"top").unwrap();
        assert_eq!(text(&folder, &top).unwrap(), "top");
        assert_eq!(std::fs::read(crate::mark::zone_stream(&top)).unwrap(), crate::mark::ZONE_IDENTIFIER);
        assert_eq!(write_new_within(&folder, &top, b"over").unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert!(text(&folder, &deep.join("note.txt")).is_err());
        assert!(write_new_within(&folder, &deep.join("new.eml"), b"x").is_err() && !deep.join("new.eml").exists());
        assert!(!base.join("outside/deep/new.eml").exists());
    }

    #[test]
    fn the_folder_stays_where_it_is_while_it_is_held() {
        let (_dir, base, folder) = place();
        let (files, held) = (base.join("files"), held_name(&folder));
        // Nothing else is in it: what keeps it a folder is the file held in it, which nobody takes away.
        std::fs::remove_dir_all(files.join("sub")).unwrap();
        assert!(held.exists());
        assert!(std::fs::remove_file(&held).is_err() && std::fs::rename(&held, base.join("x")).is_err());
        assert!(std::fs::rename(&files, base.join("old")).is_err() && std::fs::remove_dir_all(&files).is_err());
        assert!(held.exists());
        drop(folder);
        assert!(!held.exists(), "it goes with the folder");
        std::fs::rename(&files, base.join("old")).unwrap();
    }

    /// What the two above rest on: Windows makes an empty folder a junction where it is, and never one
    /// with a file in it.
    #[test]
    fn a_folder_that_is_held_cannot_be_made_a_junction() {
        let (_dir, base, folder) = place();
        let (files, outside) = (base.join("files"), base.join("outside"));
        std::fs::remove_dir_all(files.join("sub")).unwrap();
        // ERROR_DIR_NOT_EMPTY.
        assert_eq!(in_place(&base, &files, &outside), 145);
        write_new_within(&folder, &files.join("new.eml"), b"new").unwrap();
        assert!(!outside.join("new.eml").exists());
        std::fs::remove_file(files.join("new.eml")).unwrap();
        drop(folder);
        assert_eq!(in_place(&base, &files, &outside), 0, "an empty one is");
        std::fs::write(files.join("through.txt"), "x").unwrap();
        assert!(outside.join("through.txt").exists());
        // (Taken off again, so that the folder's end takes nothing in `outside` with it.)
        std::fs::remove_dir(&files).unwrap();
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

#[test]
fn only_absolute_executables_are_considered() {
    assert!(absolute_file(PathBuf::from("pdfcraft-cli")).is_none());
    let dir = tempfile::tempdir().unwrap();
    assert!(absolute_file(dir.path().join("missing.exe")).is_none());
}

/// The ArtCraft Launcher puts the helpers in `Program Files\ArtCraft\<product>` (#1383); one
/// installed by hand in `Program Files\<product>` is still found, and first, also when it is
/// under the second Program Files folder (a 32-bit build sees `Program Files (x86)` first).
#[test]
fn the_artcraft_launchers_folder_is_searched_after_the_one_installed_by_hand() {
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let roots = [first.path().to_path_buf(), second.path().to_path_buf()];
    let place = |dir: PathBuf| {
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pdfcraft-cli.exe");
        fs::write(&file, b"").unwrap();
        file.canonicalize().unwrap()
    };
    assert_eq!(installed_under(&roots, "PdfCraft", "pdfcraft-cli.exe"), None);
    let launcher = place(first.path().join("ArtCraft").join("PdfCraft"));
    assert_eq!(installed_under(&roots, "PdfCraft", "pdfcraft-cli.exe"), Some(launcher));
    let by_hand = place(second.path().join("PdfCraft"));
    assert_eq!(installed_under(&roots, "PdfCraft", "pdfcraft-cli.exe"), Some(by_hand));
    assert_eq!(installed_under(&roots, "PhotoCraft", "photocraft-cli.exe"), None);
}

/// On a Mac the helpers are looked for in PdfCraft's or PhotoCraft's app bundle, then in
/// Homebrew's `bin` on Apple silicon, then on Intel Macs (#2019): the first folder that has one
/// wins, and a folder without it is passed over.
#[test]
fn the_first_folder_that_has_the_helper_wins() {
    let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let paths: Vec<PathBuf> = dirs.iter().map(|dir| dir.path().to_path_buf()).collect();
    let name = format!("pdfcraft-cli{}", std::env::consts::EXE_SUFFIX);
    let place = |dir: &Path| helper(&dir.join(&name), true);
    assert_eq!(first_in(paths.clone(), &name), None);
    let intel = place(&paths[2]);
    assert_eq!(first_in(paths.clone(), &name), Some(intel));
    let apple_silicon = place(&paths[1]);
    assert_eq!(first_in(paths.clone(), &name), Some(apple_silicon));
    let bundle = place(&paths[0]);
    assert_eq!(first_in(paths.clone(), &name), Some(bundle));
    assert_eq!(first_in(paths, &format!("photocraft-cli{}", std::env::consts::EXE_SUFFIX)), None);
    assert_eq!(HOMEBREW_BINS, ["/opt/homebrew/bin", "/usr/local/bin"]);
}

/// A helper written at `file`, which may be run or not (on Unix, whether its execute bits are
/// set), as its canonical path.
fn helper(file: &Path, runs: bool) -> PathBuf {
    fs::write(file, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file, fs::Permissions::from_mode(if runs { 0o755 } else { 0o644 })).unwrap();
    }
    #[cfg(not(unix))]
    let _ = runs;
    file.canonicalize().unwrap()
}

/// A helper that may not be run, one copied into `/usr/local/bin` without its execute
/// permission for instance, is passed over, and the folders after it are still looked in: it
/// would only fail as it is started.
#[cfg(unix)]
#[test]
fn a_helper_that_may_not_be_run_is_passed_over() {
    let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let paths: Vec<PathBuf> = dirs.iter().map(|dir| dir.path().to_path_buf()).collect();
    let name = "pdfcraft-cli";
    let intel = helper(&paths[2].join(name), true);
    helper(&paths[1].join(name), false);
    helper(&paths[0].join(name), false);
    assert_eq!(first_in(paths.clone(), name), Some(intel));
    let apple_silicon = helper(&paths[1].join(name), true);
    assert_eq!(first_in(paths.clone(), name), Some(apple_silicon));
    fs::remove_file(paths[1].join(name)).unwrap();
    fs::remove_file(paths[2].join(name)).unwrap();
    assert_eq!(first_in(paths, name), None);
}

#[test]
fn pdf_page_counts_are_bounded() {
    assert_eq!(pdf_pages(br#"{"pages":2}"#), Ok(2));
    assert_eq!(pdf_pages(br#"{"pages":[{},{}]}"#), Ok(2));
    assert_eq!(pdf_pages(br#"{"pages":0}"#), Err(Error::Invalid));
    assert_eq!(pdf_pages(br#"{"pages":10001}"#), Err(Error::Invalid));
}

#[test]
fn only_bounded_png_output_is_decoded() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("preview.png");
    fs::write(&file, b"<html>not an image</html>").unwrap();
    assert_eq!(read_bounded(&file, 3), Err(Error::TooLarge));
    assert_eq!(decode_png(&read_bounded(&file, MAX_PNG_BYTES).unwrap()), Err(Error::Invalid));
    let png = image::RgbaImage::new(MAX_SIDE + 1, 1);
    png.save(&file).unwrap();
    assert_eq!(decode_png(&fs::read(&file).unwrap()), Err(Error::Invalid));
}

#[test]
fn no_user_configuration_paths_are_passed_to_the_helper() {
    let dir = tempfile::tempdir().unwrap();
    let command = command(Path::new("helper"), dir.path());
    assert_eq!(command.get_current_dir(), Some(dir.path()));
    assert_eq!(command.get_args().count(), 0);
    for (name, value) in command.get_envs() {
        if name != "SystemRoot" {
            assert_eq!(value, Some(dir.path().as_os_str()));
        }
    }
}

#[cfg(any(windows, unix))]
#[test]
fn a_slow_helper_is_terminated() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let (program, args) = (
        PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/WindowsPowerShell/v1.0/powershell.exe"),
        vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), "Start-Sleep -Seconds 120".into()],
    );
    #[cfg(unix)]
    let (program, args) = (PathBuf::from("/bin/sleep"), vec!["120".into()]);
    let now = Instant::now();
    let result = run_helper(
        &program,
        dir.path(),
        &args,
        &dir.path().join("preview.png"),
        MAX_PNG_BYTES,
        Stdio::null(),
        now + Duration::from_millis(100),
        &AtomicBool::new(false),
    );
    assert_eq!(result, Err(Error::TimedOut));
    // Stopped, not waited for: well short of the helper's own two minutes. Starting a helper
    // takes the system seconds when the machine is busy, so the bound is the helper's, not ours.
    assert!(now.elapsed() < Duration::from_secs(60), "the helper ran its course: {:?}", now.elapsed());
}

/// The folder an attachment waits in for its helper is in the temporary folder, which other people
/// who use the computer can list: nobody else opens it, whatever the umask leaves them.
#[cfg(unix)]
#[test]
fn nobody_else_opens_the_folder_an_attachment_is_previewed_in() {
    use std::os::unix::fs::PermissionsExt;
    let dir = workspace().unwrap();
    assert_eq!(fs::symlink_metadata(dir.path()).unwrap().permissions().mode() & 0o777, 0o700);
    let kept = dir.path().to_path_buf();
    drop(dir);
    assert!(!kept.exists(), "it goes with the preview");
}

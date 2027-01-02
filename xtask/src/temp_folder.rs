// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo xtask temp-folder`: the system's temporary folder is one everyone who uses the computer
//! lists and writes to (`/tmp` on Linux and the BSDs), so nothing of the owner's is written there
//! but through `own_temp::TempPlace` (`crates/ui-egui/src/own_temp.rs`): a new folder that only
//! the owner opens.
//!
//! So code outside the tests names the temporary folder only where `xtask/temp-folder-uses.txt`
//! lists it, with how many times and why. A file that names it more often than listed fails, and
//! so does one that names it less, so the list stays what the code does. What counts: `temp_dir`
//! (called, imported or given another name), the `tempfile` crate (its folders are open to
//! everyone unless told otherwise), the settings that say where the folder is ([`SETTINGS`]) and
//! a path straight into one ([`PLACES`]), as a string.
//!
//! It reads the source of every Rust file in the repository, whatever system or feature it is
//! compiled for, build scripts, examples and fuzz targets included: clippy sees only what the
//! machine it runs on compiles. Left out are tests alone: a crate's `tests/`, and what is under a
//! `#[cfg(test)]`, a module's own file included. A file that nothing declares is read, and so is
//! one named like a test that the program compiles.
//!
//! What it can't see: a path put together or read from outside, a name a macro builds, a helper
//! program, and the Kotlin and Swift of the phones (whose temporary folder is the app's own).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::wasm_clock::{Scan, module_file, never, walk};

pub const LIST: &str = "xtask/temp-folder-uses.txt";

/// Names in code.
const NAMES: &[&str] = &["temp_dir", "tempfile"];
/// The settings (environment variables) that say where the temporary folder is, whole strings.
const SETTINGS: &[&str] = &["\"TMPDIR\"", "\"TEMP\"", "\"TMP\""];
/// Shared temporary folders, at the start of a string.
const PLACES: &[&str] = &["\"/tmp", "\"/var/tmp", "\"/dev/shm"];

/// Each file that names the temporary folder: the lines, and what it says there.
type Uses = BTreeMap<PathBuf, Vec<(usize, &'static str)>>;

/// Whether what is under `cfg(pred)` is compiled for tests alone.
fn is_test_cfg(pred: &str) -> bool {
    never(pred, &|name, value| (name == "test" && value.is_none()).then_some(false))
}

/// Where one file names the temporary folder outside its tests, and the modules it declares.
pub fn scan(text: &str) -> Scan {
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    walk(text, false, &is_test_cfg, &|code, i, word_start| {
        let rest = code.get(i..)?;
        if rest.starts_with('"') {
            // (`code` has the insides of a string blanked, at the same places as in `text`.)
            let string = text.get(i..)?;
            let place = |p: &&&str| string.strip_prefix(**p).is_some_and(|after| after.starts_with(['/', '"']));
            return SETTINGS.iter().find(|s| string.starts_with(**s)).or_else(|| PLACES.iter().find(place)).copied();
        }
        let whole = |name: &&&str| rest.strip_prefix(**name).is_some_and(|after| !after.bytes().next().is_some_and(ident));
        NAMES.iter().filter(|_| word_start).find(whole).copied()
    })
}

/// Whether `path` is an integration test: in a `tests` folder beside a `Cargo.toml`.
fn is_integration_test(root: &Path, path: &Path) -> bool {
    path.ancestors().skip(1).any(|dir| dir.file_name().is_some_and(|n| n == "tests") && root.join(dir).with_file_name("Cargo.toml").is_file())
}

/// Each of `files` (under `root`) that names the temporary folder outside the tests, with where.
/// Tests are the files only a test declares as its module; everything else is read.
pub fn uses(root: &Path, files: &[PathBuf]) -> Result<Uses, String> {
    let mut scans = BTreeMap::new();
    for file in files {
        let text = std::fs::read_to_string(root.join(file)).map_err(|e| format!("{}: {e}", file.display()))?;
        scans.insert(file.clone(), scan(&text));
    }
    // The module files each declares, and whether for tests alone.
    let children = |file: &PathBuf| -> Vec<(PathBuf, bool)> {
        let decls = scans.get(file).map(|s| s.mods.as_slice()).unwrap_or_default();
        decls.iter().filter_map(|d| Some((inside(root, &module_file(&root.join(file), d)?)?, d.native))).collect()
    };
    let declared: BTreeSet<PathBuf> = files.iter().flat_map(children).map(|(child, _)| child).collect();
    let mut todo: Vec<PathBuf> = files.iter().filter(|f| !declared.contains(*f) && !is_integration_test(root, f)).cloned().collect();
    let mut seen = BTreeSet::new();
    while let Some(file) = todo.pop() {
        if seen.insert(file.clone()) {
            todo.extend(children(&file).into_iter().filter(|(_, test)| !test).map(|(child, _)| child));
        }
    }
    Ok(scans.into_iter().filter(|(file, s)| seen.contains(file) && !s.calls.is_empty()).map(|(file, s)| (file, s.calls)).collect())
}

/// `path` as it is under `root`, with no `..` in it.
fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    Some(path.canonicalize().ok()?.strip_prefix(root.canonicalize().ok()?).ok()?.to_path_buf())
}

/// The list: each line a path and a count, then `#` and why; blank lines and `#` lines aside.
pub fn parse_list(list: &str) -> Result<BTreeMap<PathBuf, usize>, String> {
    let mut out = BTreeMap::new();
    for (i, line) in list.lines().map(str::trim).enumerate().filter(|(_, l)| !l.is_empty() && !l.starts_with('#')) {
        let wrong = || format!("{LIST}:{}: want `<path> <count>  # why`", i + 1);
        let (entry, why) = line.split_once('#').ok_or_else(wrong)?;
        let (path, count) = entry.trim().split_once(char::is_whitespace).ok_or_else(wrong)?;
        let count = count.trim().parse().map_err(|_| wrong())?;
        if why.trim().is_empty() || out.insert(PathBuf::from(path), count).is_some() {
            return Err(wrong());
        }
    }
    Ok(out)
}

/// What is wrong, given where each file names the temporary folder and the list.
pub fn problems(found: &Uses, listed: &BTreeMap<PathBuf, usize>) -> Vec<String> {
    let mut out = Vec::new();
    for (path, uses) in found {
        let allowed = listed.get(path).copied().unwrap_or(0);
        if uses.len() != allowed {
            let places: Vec<String> = uses.iter().map(|(line, what)| format!("{what} at line {line}")).collect();
            out.push(format!("{}: {} use(s), {allowed} listed: {}", path.display(), uses.len(), places.join(", ")));
        }
    }
    out.extend(listed.keys().filter(|p| !found.contains_key(*p)).map(|p| format!("{}: no longer uses it; take it off {LIST}", p.display())));
    out
}

pub fn run(root: &Path) -> Result<(), String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "--cached", "--others", "--exclude-standard", "*.rs"])
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    // (One deleted and not committed yet is still listed.)
    let files: Vec<PathBuf> = String::from_utf8_lossy(&out.stdout).lines().map(PathBuf::from).filter(|f| root.join(f).is_file()).collect();
    if files.is_empty() {
        return Err("git ls-files names no Rust file".into());
    }
    let found = uses(root, &files)?;
    let list = std::fs::read_to_string(root.join(LIST)).map_err(|e| format!("{LIST}: {e}"))?;
    let problems = problems(&found, &parse_list(&list)?);
    if problems.is_empty() {
        println!("temp-folder: {} file(s) of {} name the temporary folder outside the tests, all listed", found.len(), files.len());
        return Ok(());
    }
    Err(format!(
        "the temporary folder is used where {LIST} doesn't say so. Everyone who uses the computer lists and writes to it: \
         put what is the owner's in a private folder, `own_temp::TempPlace` (crates/ui-egui/src/own_temp.rs):\n  {}",
        problems.join("\n  ")
    ))
}

#[cfg(test)]
#[path = "temp_folder_tests.rs"]
mod tests;

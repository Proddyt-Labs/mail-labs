// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The crates MailCraft takes from forks of its own are checked for advisories too.
//!
//! cargo-deny compares an advisory only with crates that come from crates.io, so one that comes
//! from a git repository is passed over without a word. `xtask/forks` names the same crates at the
//! same versions from crates.io, and `cargo xtask deny` checks its lock file as well; here, that
//! none of them is missing from it.

use std::collections::BTreeSet;
use std::path::Path;

/// The manifest whose lock file stands in for the forks.
pub const MANIFEST: &str = "xtask/forks/Cargo.toml";

/// Fails when a crate of the workspace's lock file comes from git and isn't in the forks' one.
pub fn check(root: &Path) -> Result<(), String> {
    let read = |path: &str| std::fs::read_to_string(root.join(path)).map_err(|e| format!("{path}: {e}"));
    let missing = missing(&read("Cargo.lock")?, &read("xtask/forks/Cargo.lock")?);
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!("no advisory would be seen for {}: name the fork's version in {MANIFEST} and update its Cargo.lock", missing.join(", ")))
}

/// The crates `workspace` takes from git that `forks` doesn't have from crates.io at that version.
pub fn missing(workspace: &str, forks: &str) -> Vec<String> {
    let audited: BTreeSet<String> = packages(forks).into_iter().filter(|(_, source)| source.starts_with("registry+")).map(|(p, _)| p).collect();
    packages(workspace).into_iter().filter(|(p, source)| source.starts_with("git+") && !audited.contains(p)).map(|(p, _)| p).collect()
}

/// Each package of a lock file as `name version`, with its source (empty for one of our own).
fn packages(lock: &str) -> Vec<(String, String)> {
    let lock = lock.replace("\r\n", "\n");
    lock.split("[[package]]\n")
        .skip(1)
        .map(|package| {
            let value = |key: &str| {
                let quoted = package.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(" = "));
                quoted.unwrap_or_default().trim_matches('"').to_string()
            };
            (format!("{} {}", value("name"), value("version")), value("source"))
        })
        .collect()
}

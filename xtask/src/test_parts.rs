// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The parts CI divides the workspace's tests into, a machine each: on Windows and macOS, and on
//! Linux for a pull request (building and testing it all took one Windows machine about an hour). `XTASK_TEST_PART` names the part
//! `cargo xtask ci` tests; empty or `all`, the whole workspace. The last part, `rest`, is every
//! package the others don't name, so a new one is tested without being listed here.

/// The parts that name their packages, chosen so that each takes about as long as the others.
pub const NAMED: &[(&str, &[&str])] = &[("core", &["mailcraft-engine", "mailcraft-model", "mailcraft-ews"]), ("ui", &["mailcraft-ui-egui"])];
pub const REST: &str = "rest";
pub const ALL: &str = "all";

/// Cargo's arguments that select a part's packages.
pub fn args(part: &str) -> Result<Vec<&'static str>, String> {
    if part.is_empty() || part == ALL {
        return Ok(vec!["--workspace"]);
    }
    if part == REST {
        let named = NAMED.iter().flat_map(|(_, packages)| packages.iter());
        return Ok(std::iter::once("--workspace").chain(named.flat_map(|p| ["--exclude", *p])).collect());
    }
    match NAMED.iter().find(|(name, _)| *name == part) {
        Some((_, packages)) => Ok(packages.iter().flat_map(|p| ["--package", *p]).collect()),
        None => Err(format!("test: no part `{part}` (XTASK_TEST_PART)")),
    }
}

#[cfg(test)]
#[path = "test_parts_tests.rs"]
mod tests;

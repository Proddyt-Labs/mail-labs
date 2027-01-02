// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::forks::{check, missing};

fn package(name: &str, version: &str, source: &str) -> String {
    format!("[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"{source}\"\n\n")
}

const GIT: &str = "git+https://example.org/fork?rev=1#1";
const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";

#[test]
fn every_fork_of_the_workspace_is_checked_for_advisories() {
    check(&super::root()).unwrap();
}

#[test]
fn a_fork_that_is_missing_or_at_another_version_is_told() {
    let workspace = package("a", "1.0.0", GIT) + &package("b", "2.0.0", GIT) + &package("c", "3.0.0", REGISTRY);
    let all = package("a", "1.0.0", REGISTRY) + &package("b", "2.0.0", REGISTRY);
    assert!(missing(&workspace, &all).is_empty());
    assert!(missing(&workspace.replace('\n', "\r\n"), &all).is_empty());
    let older = package("a", "1.0.0", REGISTRY) + &package("b", "1.9.0", REGISTRY);
    assert_eq!(missing(&workspace, &older), ["b 2.0.0"]);
    // From git there too, cargo-deny would pass over it again.
    let from_git = package("a", "1.0.0", GIT) + &package("b", "2.0.0", REGISTRY);
    assert_eq!(missing(&workspace, &from_git), ["a 1.0.0"]);
}

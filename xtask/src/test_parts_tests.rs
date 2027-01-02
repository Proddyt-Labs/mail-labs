// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

/// Cargo only warns about an `--exclude` it doesn't know, so a renamed package would be left
/// out of its part and tested in `rest` unnoticed.
#[test]
fn every_named_package_is_in_the_workspace_and_in_one_part() {
    let root = crate::root();
    let known: Vec<String> = crate::affected::packages(&crate::metadata().unwrap(), &root).unwrap().into_iter().map(|p| p.name).collect();
    let mut named: Vec<&str> = NAMED.iter().flat_map(|(_, packages)| packages.iter().copied()).collect();
    for p in &named {
        assert!(known.iter().any(|k| k == p), "{p} is not a package of the workspace");
    }
    let count = named.len();
    named.sort_unstable();
    named.dedup();
    assert_eq!(named.len(), count, "a package is in two parts");
}

#[test]
fn the_rest_leaves_out_exactly_what_the_other_parts_test() {
    let rest = args(REST).unwrap();
    assert_eq!(rest[0], "--workspace");
    let left_out: Vec<&str> = rest[1..].chunks(2).map(|c| c[1]).collect();
    assert!(rest[1..].chunks(2).all(|c| c[0] == "--exclude"));
    let tested: Vec<&str> = NAMED.iter().flat_map(|(part, _)| args(part).unwrap()).filter(|a| *a != "--package").collect();
    assert_eq!(left_out, tested);
}

#[test]
fn no_part_is_the_whole_workspace_and_an_unknown_one_is_refused() {
    assert_eq!(args("").unwrap(), ["--workspace"]);
    assert_eq!(args(ALL).unwrap(), ["--workspace"]);
    assert!(args("cor").is_err());
}

/// The step that tests GNOME account linking runs beside `rest` on a pull request. With other
/// packages than that part's, it would build the workspace again.
#[test]
fn the_gnome_step_builds_what_the_rest_built() {
    let ci = std::fs::read_to_string(crate::root().join(".github/workflows/ci.yml")).unwrap();
    let line = ci.lines().find(|l| l.trim_start().starts_with("PACKAGES:")).unwrap();
    assert!(line.contains(&format!("matrix.part == 'rest' && '{}' || '--workspace'", args(REST).unwrap().join(" "))), "{line}");
}

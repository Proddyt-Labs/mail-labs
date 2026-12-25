// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

/// (Windows checks the document out with its own line endings, and the tests look for several lines.)
fn real() -> String {
    std::fs::read_to_string(crate::root().join(DOC)).unwrap().replace("\r\n", "\n")
}

/// A document made for the tests, in the form of the real one, whose rows' statuses change as gaps are
/// closed: a PASS each, but for these.
const NOT_PASS: &[(&str, &str)] =
    &[("DASA-1.2.2", "FAIL"), ("DASA-2.1.2", "FAIL"), ("DASA-3.2.1", "FAIL"), ("DASA-1.2.4", "UNKNOWN"), ("DASA-1.9.1", "UNKNOWN")];

fn made() -> String {
    let rows: String = ids()
        .iter()
        .map(|id| {
            let status = NOT_PASS.iter().find(|(i, _)| i == id).map_or("PASS", |(_, s)| s);
            let missing = if status == "UNKNOWN" { " **Missing:** a look." } else { "" };
            format!("| {id} | APP | words | {status} | V8: seen.{missing} | look | files |\n")
        })
        .collect();
    format!(
        "# Baseline\n{PIN}\n| CASA | 48 | 0 | 0 | 0 | 48 |\n| DASA | 36 | 3 | 2 | 0 | 41 |\n\n## The requirements\n\n{rows}\n\
         ## Exceptions\n\n| ID | Reason | Owner | Expires (YYYY-MM-DD) |\n|---|---|---|---|\n\n\
         ## Found, not caused\n\n| ID | What was found | How it is known to have been there before | Found (YYYY-MM-DD) |\n|---|---|---|---|\n"
    )
}

/// That document with the row of `id` put through `change`.
fn with_row(id: &str, change: impl Fn(&str) -> String) -> String {
    let start = format!("| {id} | ");
    let mut in_rows = false;
    let mut hit = 0;
    let out: Vec<String> = made()
        .lines()
        .map(|l| {
            if l.starts_with("## ") {
                in_rows = l == "## The requirements";
            }
            if in_rows && l.starts_with(&start) {
                hit += 1;
                change(l)
            } else {
                l.to_string()
            }
        })
        .collect();
    assert_eq!(hit, 1, "{id}");
    out.join("\n")
}

fn says(problems: &[String], words: &str) -> bool {
    problems.iter().any(|p| p.contains(words))
}

#[test]
fn the_specification_has_48_and_41_requirements() {
    let all = ids();
    assert_eq!(all.iter().filter(|i| i.starts_with("CASA-")).count(), 48);
    assert_eq!(all.iter().filter(|i| i.starts_with("DASA-")).count(), 41);
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), 89);
    assert!(all.contains(&"CASA-5.1.10".to_string()) && all.contains(&"DASA-1.10.2".to_string()));
}

#[test]
fn the_baseline_in_the_repository_holds() {
    assert_eq!(check(&real()), Vec::<String>::new());
    // What the tests of exceptions and of what was found look for is in it.
    for head in
        ["| ID | Reason | Owner | Expires (YYYY-MM-DD) |", "| ID | What was found | How it is known to have been there before | Found (YYYY-MM-DD) |"]
    {
        assert!(real().contains(head), "{head}");
    }
    assert_eq!(check(&made()), Vec::<String>::new(), "and the one made for the tests is as good");
}

#[test]
fn a_row_removed_doubled_or_made_up_is_found() {
    for id in ids() {
        assert!(says(&check(&with_row(&id, |_| String::new())), &format!("{id} has no row")), "{id}");
    }
    assert!(says(&check(&with_row("DASA-1.1.1", |l| format!("{l}\n{l}"))), "DASA-1.1.1 has 2 rows"));
    assert!(says(&check(&with_row("DASA-1.1.1", |l| l.replacen("DASA-1.1.1", "DASA-9.9.9", 1))), "DASA-9.9.9 is no requirement"));
}

#[test]
fn a_status_that_is_none_an_empty_column_and_an_unknown_with_nothing_missing_are_found() {
    assert!(says(&check(&with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "| Met |", 1))), "has the status `Met`"));
    assert!(says(&check(&with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "|  |", 1))), "has an empty column"));
    assert!(says(&check(&with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "| PASS | more |", 1))), "has 8 columns"));
    assert!(says(&check(&with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "| UNKNOWN |", 1))), "doesn't say what is missing"));
}

#[test]
fn counts_that_dont_agree_with_the_rows_are_found() {
    assert!(says(&check(&with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "| FAIL |", 1))), "the counts don't agree"));
}

#[test]
fn evidence_that_is_gone_is_found() {
    let text = with_row("DASA-2.1.1", |l| l.replacen("V8:", "`crates/gone.rs: thing`, `a_test_that_was_deleted`:", 1));
    let problems = missing_evidence(&text, |p| p != "crates/gone.rs", &BTreeMap::new());
    assert!(says(&problems, "names `crates/gone.rs`"));
    assert!(says(&problems, "names `a_test_that_was_deleted`"));
    let mut found = BTreeSet::new();
    functions_in("pub fn one_two_three() {}\nasync fn four<'a>(x: &'a str) {}", &mut found);
    assert!(found.contains("one_two_three") && found.contains("four"));
}

#[test]
fn evidence_is_looked_for_in_the_file_it_is_said_to_be_in() {
    let sources: BTreeMap<String, String> =
        [("crates/a/src/one.rs", "fn never_panics_at_all() {}\nfn short() {}"), ("crates/b/src/two.rs", "fn never_panics_at_all() {}\nstruct Kept;")]
            .map(|(path, source)| (path.to_string(), source.to_string()))
            .into();
    let problems = |evidence: &str| {
        let text = format!("## The requirements\n| DASA-2.1.1 | a | b | PASS | {evidence} | c | d |\n");
        missing_evidence(&text, |p| sources.contains_key(p), &sources)
    };
    for fine in [
        "`crates/a/src/one.rs`: `never_panics_at_all`, `short`",
        "`one.rs`: `short` and `never_panics_at_all`; `two.rs`: `Kept::new_is_not_looked_for()`",
        "`crates/b/src/two.rs: Kept`",
        "`one.rs`, `Elsewhere`",
        "`one.rs`; test `never_panics_at_all`",
    ] {
        assert_eq!(problems(fine), Vec::<String>::new(), "{fine}");
    }
    assert!(says(&problems("`crates/b/src/two.rs`: `short`"), "`short` is in `crates/b/src/two.rs`"));
    assert!(says(&problems("`crates/b/src/two.rs: short`"), "`short` is in `crates/b/src/two.rs`"));
    assert!(says(&problems("`one.rs`: `short`, `gone`"), "`gone` is in `one.rs`"), "every name after the file");
    assert!(says(&problems("`three.rs`"), "no Rust file ends in that"));
}

#[test]
fn nothing_becomes_not_applicable_without_the_owner_and_a_fail_that_is_unknown_is_said() {
    let old = made();
    for (id, was) in [("DASA-1.2.2", "FAIL"), ("DASA-1.9.1", "UNKNOWN")] {
        let gone = with_row(id, |l| l.replacen(&format!("| {was} |"), "| N/A |", 1));
        let (bad, _) = worse(&old, &gone, "2026-12-22");
        assert!(says(&bad, &format!("{id} went from {was} to N/A")) && !says(&bad, "Found, not caused"), "{id}");
        let head = "| ID | Reason | Owner | Expires (YYYY-MM-DD) |\n|---|---|---|---|";
        let row = format!("{head}\n| {id} | why | who | 2027-01-31 |");
        let (bad, said) = worse(&old, &gone.replacen(head, &row, 1), "2026-12-22");
        assert!(bad.is_empty() && says(&said, "check that the owner approved it"), "{id}: {bad:?}");
    }
    let unsure = with_row("DASA-1.2.2", |l| l.replacen("| FAIL |", "| UNKNOWN |", 1));
    let (bad, said) = worse(&old, &unsure, "2026-12-22");
    assert!(bad.is_empty() && says(&said, "DASA-1.2.2 went from FAIL to UNKNOWN"));
}

#[test]
fn an_exception_that_has_ended_is_said() {
    let text = "## Exceptions\n| ID | Reason | Owner | Expires (YYYY-MM-DD) |\n|---|---|---|---|\n| DASA-2.1.1 | why | who | 2026-12-21 |\n";
    assert!(says(&expired(text, "2026-12-22"), "the exception for DASA-2.1.1 ended on 2026-12-21"));
    assert!(expired(text, "2026-12-21").is_empty(), "it holds on its last day");
}

#[test]
fn a_worse_status_needs_an_exception_that_has_not_expired() {
    let old = made();
    let lost = with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "| UNKNOWN |", 1));
    assert!(says(&worse(&old, &lost, "2026-12-22").0, "DASA-2.1.1 went from PASS to UNKNOWN"));
    let dodged = with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "| N/A |", 1));
    assert!(says(&worse(&old, &dodged, "2026-12-22").0, "from PASS to N/A"));
    let failed = with_row("DASA-1.9.1", |l| l.replacen("| UNKNOWN |", "| FAIL |", 1));
    assert!(says(&worse(&old, &failed, "2026-12-22").0, "from UNKNOWN to FAIL"));

    let head = "| ID | Reason | Owner | Expires (YYYY-MM-DD) |\n|---|---|---|---|";
    assert!(lost.contains(head));
    let with = |row: &str| lost.replacen(head, &format!("{head}\n{row}"), 1);
    let (bad, let_through) = worse(&old, &with("| DASA-2.1.1 | why | who | 2027-01-31 |"), "2026-12-22");
    assert!(bad.is_empty() && says(&let_through, "check that the owner approved it"), "let through, and said");
    for row in [
        "| DASA-2.1.1 | why | who | 2026-12-21 |",
        "| DASA-2.1.1 |  | who | 2027-01-31 |",
        "| DASA-2.1.1 | why | who | never |",
        "| DASA-2.1.1 | why | who | 2026-13-01 |",
        "| DASA-2.1.1 | why | who | 2027-02-29 |",
    ] {
        assert!(!worse(&old, &with(row), "2026-12-22").0.is_empty(), "{row}");
    }
}

#[test]
fn a_problem_that_was_there_before_is_said_and_blocks_nothing() {
    let old = made();
    let head = "| ID | What was found | How it is known to have been there before | Found (YYYY-MM-DD) |\n|---|---|---|---|";
    let with = |text: &str, row: &str| {
        assert!(text.contains(head));
        text.replacen(head, &format!("{head}\n{row}"), 1)
    };
    let row = "| DASA-2.1.1 | what | in v0.18.0 | 2026-12-22 |";
    for now in ["FAIL", "UNKNOWN"] {
        let corrected = with_row("DASA-2.1.1", |l| l.replacen("| PASS |", &format!("| {now} |"), 1));
        let (bad, said) = worse(&old, &with(&corrected, row), "2026-12-22");
        assert!(bad.is_empty() && says(&said, "check that the base has the problem"), "{now}");
        // A row from an earlier change excuses nothing.
        assert!(!worse(&with(&old, row), &with(&corrected, row), "2026-12-22").0.is_empty(), "{now}");
        for row in [
            "| DASA-2.1.2 | what | in v0.18.0 | 2026-12-22 |",
            "| DASA-2.1.1 |  | in v0.18.0 | 2026-12-22 |",
            "| DASA-2.1.1 | what |  | 2026-12-22 |",
            "| DASA-2.1.1 | what | in v0.18.0 | lately |",
        ] {
            assert!(!worse(&old, &with(&corrected, row), "2026-12-22").0.is_empty(), "{row}");
        }
    }
    let dodged = with_row("DASA-2.1.1", |l| l.replacen("| PASS |", "| N/A |", 1));
    assert!(!worse(&old, &with(&dodged, row), "2026-12-22").0.is_empty(), "nothing found makes a requirement not apply");
}

#[test]
fn a_better_status_and_a_document_from_before_the_ids_are_no_regression() {
    let better = with_row("DASA-1.9.1", |l| l.replacen("| UNKNOWN |", "| PASS |", 1));
    assert!(worse(&made(), &better, "2026-12-22").0.is_empty());
    assert!(worse("## The requirements\n| 1.1.1 | 2.2.1 | a | b | Met |\n", &made(), "2026-12-22").0.is_empty());
}

#[test]
fn results_are_held_against_the_rows() {
    let text = made();
    let against = |known: &str, results: &str| super::against(&text, known, results, |_| false);
    assert!(says(&against("", "DASA-2.1.1 bad x: ASLR\n").0, "DASA-2.1.1 is PASS"));
    assert!(says(&against("DASA-2.1.1 x: ASLR", "DASA-2.1.1 bad x: ASLR\n").0, "DASA-2.1.1 is PASS"), "the list waives no PASS");
    assert!(says(&against("", "DASA-1.2.4 bad a key\n").0, "DASA-1.2.4 is UNKNOWN"));
    assert!(against("", "DASA-2.1.1 ok x: ASLR\n").0.is_empty());
    assert!(!against("", "").0.is_empty(), "no results is no pass");
    assert!(!against("", "DASA-2.1.1 maybe\n").0.is_empty());
}

#[test]
fn a_gap_fixed_before_the_release_that_has_the_fix_is_a_warning() {
    let fixed = with_row("DASA-2.1.2", |l| l.replacen("| FAIL |", "| PASS |", 1));
    let results = "DASA-2.1.2 bad x: Control Flow Guard\nDASA-2.1.1 bad x: ASLR\n";
    let (bad, notes) = against(&fixed, "", results, |check| check == "DASA-2.1.2 x: Control Flow Guard");
    assert!(says(&notes, "::warning::the release from before this change fails this"));
    assert!(bad.len() == 1 && says(&bad, "DASA-2.1.1 is PASS"), "what the release wasn't known to fail still fails");
    assert_eq!(against(&fixed, "", results, |_| false).0.len(), 2, "a release is held to its own baseline");
    // Its row still a FAIL, the line taken out of the list.
    let (bad, _) = against(&made(), "", "DASA-2.1.2 bad x: Control Flow Guard\n", |_| true);
    assert!(bad.is_empty());
}

#[test]
fn a_known_failure_hides_no_other_of_its_requirement() {
    let known = "# why\nDASA-3.2.1 app: stapled\n";
    let (bad, notes) = against(&made(), known, "DASA-3.2.1 bad app: stapled\nDASA-3.2.1 ok app: signed\n", |_| false);
    assert!(bad.is_empty() && notes.len() == 2);
    let (bad, _) = against(&made(), known, "DASA-3.2.1 bad app: stapled\nDASA-3.2.1 bad app: signed\n", |_| false);
    assert!(bad.len() == 1 && says(&bad, "which is new"));
    let (bad, notes) = against(&made(), known, "DASA-3.2.1 ok app: stapled\n", |_| false);
    assert!(bad.is_empty() && says(&notes, "take it out"));
}

#[test]
fn dates_are_the_calendars() {
    assert_eq!(date(0), "1970-01-01");
    assert_eq!(date(11_016), "2000-02-29");
    assert_eq!(date(20_454), "2026-01-01");
}

#[test]
fn a_branch_is_compared_with_where_it_left_the_base() {
    let dir = std::env::temp_dir().join(format!("mailcraft-baseline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |args: &[&str]| {
        let who = ["-c", "user.name=test", "-c", "user.email=test@example.org", "-c", "commit.gpgsign=false"];
        git(&dir, &[&who[..], args].concat()).unwrap().trim().to_string()
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["commit", "-q", "--allow-empty", "-m", "one"]);
    let left = run(&["rev-parse", "HEAD"]);
    run(&["switch", "-qc", "branch"]);
    run(&["commit", "-q", "--allow-empty", "-m", "two"]);
    run(&["switch", "-q", "main"]);
    run(&["commit", "-q", "--allow-empty", "-m", "three"]);
    run(&["switch", "-q", "branch"]);
    assert_eq!(branched_from(&dir, "main"), left);
    // A merge commit's first parent, as in CI, is its own base.
    run(&["merge", "-q", "--no-edit", "main"]);
    assert_eq!(branched_from(&dir, "HEAD^1"), run(&["rev-parse", "HEAD^1"]));
    run(&["switch", "-q", "--orphan", "elsewhere"]);
    run(&["commit", "-q", "--allow-empty", "-m", "four"]);
    assert_eq!(branched_from(&dir, "main"), "main", "nothing in common");
    std::fs::remove_dir_all(&dir).unwrap();
}

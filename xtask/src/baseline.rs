// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo xtask baseline [--base <rev>] [--results <file> [--released <rev>]]`: the security baseline
//! (`docs/casa-requirements.md`) holds what it says it holds.
//!
//! - Each of the 48 CASA and 41 DASA requirements of the pinned specification has exactly one row,
//!   with every column filled in and one of the four statuses; an UNKNOWN says what is missing.
//! - The table of counts agrees with the rows.
//! - The files the evidence names exist, and what it names in one (`a/b.rs`: `name`) is in it. A
//!   test or function named by itself is looked for by its long name in every Rust file, so one that
//!   shares its name with another needs its file beside it for its deletion to be noticed.
//! - An exception whose date has passed is a warning.
//! - `--base <rev>`: no status is worse than at `<rev>` without an exception that has not expired,
//!   or a new row saying that the problem was found and not caused by the change. Nothing becomes
//!   N/A without an exception, and a FAIL that becomes UNKNOWN is a warning.
//! - `--results <file>`: what the release artifact checks found (`<ID> ok|bad <words>` a line)
//!   agrees with the rows: a `bad` passes only when its row is a FAIL and that very check is in
//!   `xtask/artifact-failures.txt`, so a known gap hides no new one.
//!   With `--released <rev>` (a pull request, whose results are of a release made before it), what
//!   the release was known to fail at `<rev>` is a warning: a gap can be fixed and its row made a
//!   PASS before the release that has the fix.
//!
//! It can't tell whether the evidence shows what a row says: whoever changes a row does.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

pub const DOC: &str = "docs/casa-requirements.md";
/// The commit of the specification the rows are read against (the document must name it).
const PIN: &str = "63be51be0977512225c0bedf69c5dd69b98eab90";
const COLUMNS: usize = 7;
/// The artifact checks known to fail, one a line: `<ID> <words>`, as the checks write them.
const FAILURES: &str = "xtask/artifact-failures.txt";

/// How many requirements each group of the pinned specification has.
const CASA: &[(&str, u8)] = &[
    ("1.1", 3),
    ("1.2", 1),
    ("1.3", 4),
    ("2.1", 1),
    ("2.2", 3),
    ("2.3", 4),
    ("2.4", 1),
    ("3.1", 6),
    ("3.2", 2),
    ("3.3", 1),
    ("4.1", 4),
    ("5.1", 10),
    ("5.2", 1),
    ("6.1", 1),
    ("6.2", 1),
    ("6.3", 1),
    ("6.4", 1),
    ("6.5", 1),
    ("6.6", 1),
    ("6.7", 1),
];
const DASA: &[(&str, u8)] = &[
    ("1.1", 3),
    ("1.2", 4),
    ("1.3", 3),
    ("1.4", 4),
    ("1.5", 2),
    ("1.6", 3),
    ("1.7", 2),
    ("1.8", 2),
    ("1.9", 1),
    ("1.10", 2),
    ("2.1", 4),
    ("2.2", 1),
    ("2.3", 1),
    ("3.1", 2),
    ("3.2", 1),
    ("3.3", 2),
    ("4.1", 3),
    ("4.2", 1),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Pass,
    Fail,
    Unknown,
    NotApplicable,
}

impl Status {
    const ALL: [Status; 4] = [Status::Pass, Status::Fail, Status::Unknown, Status::NotApplicable];

    fn read(text: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|s| s.word() == text)
    }

    fn word(self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Fail => "FAIL",
            Status::Unknown => "UNKNOWN",
            Status::NotApplicable => "N/A",
        }
    }
}

/// A requirement's row: where it is, its status when that is one, and its evidence.
#[derive(Debug)]
struct Row {
    id: String,
    line: usize,
    status: Option<Status>,
    evidence: String,
}

/// Every ID of the pinned specification, `CASA-1.1.1` to `DASA-4.2.1`.
pub fn ids() -> Vec<String> {
    let of = |name: &str, groups: &[(&str, u8)]| -> Vec<String> {
        groups.iter().flat_map(|(group, n)| (1..=*n).map(move |i| format!("{group}.{i}"))).map(|id| format!("{name}-{id}")).collect()
    };
    let mut all = of("CASA", CASA);
    all.extend(of("DASA", DASA));
    all
}

/// The text of `# …Requirements` down to the next `## `: the rows. Other tables of the document
/// (what changed, the exceptions) name IDs too, and aren't rows.
fn section<'a>(text: &'a str, heading: &str) -> Vec<(usize, &'a str)> {
    let mut lines = text.lines().enumerate().skip_while(|(_, l)| l.trim_end() != heading);
    lines.next();
    lines.take_while(|(_, l)| !l.starts_with("## ")).map(|(i, l)| (i + 1, l)).collect()
}

fn cells(line: &str) -> Option<Vec<&str>> {
    let inner = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    Some(inner.split('|').map(str::trim).collect())
}

/// The rows of `text`, and what is wrong with how they are written.
fn rows(text: &str) -> (Vec<Row>, Vec<String>) {
    let (mut rows, mut problems) = (Vec::new(), Vec::new());
    for (line, l) in section(text, "## The requirements") {
        let Some(cells) = cells(l) else { continue };
        let Some(id) = cells.first().filter(|c| c.starts_with("CASA-") || c.starts_with("DASA-")) else { continue };
        if cells.len() != COLUMNS {
            problems.push(format!("{DOC}:{line}: {id} has {} columns, not {COLUMNS}", cells.len()));
        }
        if cells.iter().any(|c| c.is_empty()) {
            problems.push(format!("{DOC}:{line}: {id} has an empty column"));
        }
        let word = cells.get(3).copied().unwrap_or_default();
        let status = Status::read(word);
        if status.is_none() {
            problems.push(format!("{DOC}:{line}: {id} has the status `{word}`, not PASS, FAIL, UNKNOWN or N/A"));
        }
        let evidence = cells.get(4).copied().unwrap_or_default().to_string();
        if status == Some(Status::Unknown) && !evidence.contains("**Missing:**") {
            problems.push(format!("{DOC}:{line}: {id} is UNKNOWN and doesn't say what is missing (`**Missing:** …`)"));
        }
        rows.push(Row { id: (*id).to_string(), line, status, evidence });
    }
    (rows, problems)
}

/// What is wrong with the document by itself.
pub fn check(text: &str) -> Vec<String> {
    let (rows, mut problems) = rows(text);
    if !text.contains(PIN) {
        problems.push(format!("{DOC}: doesn't name the pinned commit {PIN}"));
    }
    let known: BTreeSet<String> = ids().into_iter().collect();
    let mut seen: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for row in &rows {
        seen.entry(&row.id).or_default().push(row.line);
        if !known.contains(&row.id) {
            problems.push(format!("{DOC}:{}: {} is no requirement of the pinned specification", row.line, row.id));
        }
    }
    for id in ids() {
        match seen.get(id.as_str()).map(Vec::as_slice) {
            None => problems.push(format!("{DOC}: {id} has no row")),
            Some([_]) => {}
            Some(lines) => problems.push(format!("{DOC}: {id} has {} rows (lines {lines:?})", lines.len())),
        }
    }
    for name in ["CASA", "DASA"] {
        let count = |s: Status| rows.iter().filter(|r| r.id.starts_with(name) && r.status == Some(s)).count();
        let of = Status::ALL.map(count);
        let want = format!("| {name} | {} | {} | {} | {} | {} |", of[0], of[1], of[2], of[3], of.iter().sum::<usize>());
        if !text.lines().any(|l| l.trim_end() == want) {
            problems.push(format!("{DOC}: the counts don't agree with the rows; the {name} line should be `{want}`"));
        }
    }
    problems
}

/// The words in backticks of `text`.
fn quoted(text: &str) -> impl Iterator<Item = &str> {
    text.split('`').skip(1).step_by(2)
}

/// The repository file a piece of evidence names, without its symbol (`a/b.rs: name`).
fn file_named(word: &str) -> Option<&str> {
    const TOPS: &[&str] = &["crates/", "apps/", "packaging/", "docs/", "xtask/", "fuzz/", ".github/", ".cargo/"];
    let path = word.split([':', ' ']).next()?;
    (TOPS.iter().any(|t| path.starts_with(t)) && !path.contains(['*', '{', '<'])).then_some(path)
}

/// A test or function a piece of evidence names: a long name in snake case (not a C symbol, which
/// begins with an underscore).
fn function_named(word: &str) -> Option<&str> {
    let plain = !word.starts_with('_') && word.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    (plain && word.bytes().filter(|b| *b == b'_').count() >= 2).then_some(word)
}

/// Whether `name` is in `source` as a whole word.
fn has_word(source: &str, name: &str) -> bool {
    source.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| w == name)
}

/// What a piece of evidence says is in a file: the last part of `a::b`, when it is a plain name.
fn symbol_named(word: &str) -> Option<&str> {
    let name = word.rsplit("::").next()?;
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then_some(name)
}

/// The Rust files `word` names, by a path or only the end of one (`oauth.rs`); None: no Rust file's name.
fn rust_files<'a>(word: &str, sources: &'a BTreeMap<String, String>) -> Option<Vec<&'a str>> {
    let plain = word.ends_with(".rs") && !word.contains([' ', '*', '{', '<']);
    plain.then(|| {
        let end = format!("/{word}");
        sources.iter().filter(|(path, _)| *path == word || path.ends_with(&end)).map(|(_, source)| source.as_str()).collect()
    })
}

/// The names each piece of evidence says are in a Rust file: `file`: `name`, `name` and `name`, or
/// `file: name`.
fn names_in_files(evidence: &str) -> Vec<(&str, &str)> {
    let pieces: Vec<&str> = evidence.split('`').collect();
    let mut found = Vec::new();
    let mut file: Option<&str> = None;
    for (i, word) in pieces.iter().enumerate().skip(1).step_by(2) {
        let before = pieces.get(i - 1).copied().unwrap_or_default();
        let follows = if file.is_some_and(|f| pieces.get(i.wrapping_sub(2)) == Some(&f)) { before == ": " } else { matches!(before, ", " | " and ") };
        if let Some((path, name)) = word.split_once(": ") {
            file = None;
            if path.ends_with(".rs") {
                found.push((path, name));
            }
        } else if word.ends_with(".rs") {
            file = Some(word);
        } else if let Some(f) = file.filter(|_| follows) {
            found.push((f, word));
        } else {
            file = None;
        }
    }
    found
}

/// The files, and the names in them, that the evidence gives and that aren't there. `sources` is
/// every Rust file of the repository.
fn missing_evidence(text: &str, exists: impl Fn(&str) -> bool, sources: &BTreeMap<String, String>) -> Vec<String> {
    let mut functions = BTreeSet::new();
    sources.values().for_each(|s| functions_in(s, &mut functions));
    let mut problems = Vec::new();
    for row in rows(text).0 {
        let at = format!("{DOC}:{}: {}", row.line, row.id);
        for word in quoted(&row.evidence) {
            if let Some(path) = file_named(word) {
                if !exists(path) {
                    problems.push(format!("{at} names `{path}`, which isn't there"));
                }
            } else if rust_files(word, sources).is_some_and(|files| files.is_empty()) {
                problems.push(format!("{at} names `{word}`, and no Rust file ends in that"));
            }
            if let Some(name) = function_named(word)
                && !functions.contains(name)
            {
                problems.push(format!("{at} names `{name}`, and no Rust file has a function of that name"));
            }
        }
        for (file, word) in names_in_files(&row.evidence) {
            // (A file that isn't there is said above.)
            if let (Some(name), Some(files)) = (symbol_named(word), rust_files(file, sources))
                && !files.is_empty()
                && !files.iter().any(|source| has_word(source, name))
            {
                problems.push(format!("{at} says `{name}` is in `{file}`, and it isn't"));
            }
        }
    }
    problems
}

/// The names after `fn ` in Rust source.
fn functions_in(source: &str, into: &mut BTreeSet<String>) {
    for piece in source.split("fn ").skip(1) {
        let name: String = piece.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if !name.is_empty() {
            into.insert(name);
        }
    }
}

/// The IDs with an exception that names a reason and an owner and holds on `today`
/// (`YYYY-MM-DD`, which sorts as text).
fn excepted(text: &str, today: &str) -> BTreeSet<String> {
    section(text, "## Exceptions")
        .into_iter()
        .filter_map(|(_, l)| match cells(l)?.as_slice() {
            [id, reason, owner, until] if !reason.is_empty() && !owner.is_empty() && crate::docs_log::is_date(until) && *until >= today => {
                Some((*id).to_string())
            }
            _ => None,
        })
        .collect()
}

/// What to say of the exceptions whose date has passed: each was for a time, and that is over.
fn expired(text: &str, today: &str) -> Vec<String> {
    section(text, "## Exceptions")
        .into_iter()
        .filter_map(|(line, l)| match cells(l)?.as_slice() {
            [id, _, owner, until] if crate::docs_log::is_date(until) && *until < today => Some(format!(
                "{DOC}:{line}: the exception for {id} ended on {until}: fix what it covers, ask the owner ({owner}) to renew it, or take the row out if nothing needs it"
            )),
            _ => None,
        })
        .collect()
}

/// The IDs with a row under "Found, not caused" that says what was found, how it is known to have been
/// there before, and when. `old`'s rows don't count: each covers only the change that adds it.
fn found(old: &str, new: &str) -> BTreeSet<String> {
    const HEADING: &str = "## Found, not caused";
    let before: BTreeSet<Vec<&str>> = section(old, HEADING).into_iter().filter_map(|(_, l)| cells(l)).collect();
    section(new, HEADING)
        .into_iter()
        .filter_map(|(_, l)| cells(l))
        .filter(|row| !before.contains(row))
        .filter_map(|row| match row.as_slice() {
            [id, what, shown, date] if !what.is_empty() && !shown.is_empty() && crate::docs_log::is_date(date) => Some((*id).to_string()),
            _ => None,
        })
        .collect()
}

/// The rows of `new` that are worse than in `old`: a PASS that is anything else, and anything that
/// has become FAIL or N/A (that a requirement doesn't apply is the owner's word). A document from
/// before the IDs had their prefixes has no rows to compare.
///
/// The second list is what an exception, or a problem found and not caused, let through, and each
/// FAIL that is now UNKNOWN. That it is
/// so is for whoever reviews the change to see: the document can't prove it, as the change may have written both.
fn worse(old: &str, new: &str, today: &str) -> (Vec<String>, Vec<String>) {
    let before: BTreeMap<String, Status> = rows(old).0.into_iter().filter_map(|r| Some((r.id, r.status?))).collect();
    let (excepted, found) = (excepted(new, today), found(old, new));
    let (mut problems, mut let_through) = (Vec::new(), Vec::new());
    for row in rows(new).0 {
        let (Some(now), Some(was)) = (row.status, before.get(&row.id).copied()) else { continue };
        let change = format!("{} went from {} to {}", row.id, was.word(), now.word());
        if (was, now) == (Status::Fail, Status::Unknown) {
            let_through.push(format!("{change}: check that what failed is gone, and not only no longer known"));
            continue;
        }
        let bad = now != was && (was == Status::Pass || matches!(now, Status::Fail | Status::NotApplicable));
        if !bad {
            continue;
        }
        if excepted.contains(&row.id) {
            let_through.push(format!("{change} under an exception: check that the owner approved it, before this is merged"));
        } else if now != Status::NotApplicable && found.contains(&row.id) {
            let_through.push(format!("{change}, said to be found and not caused by this change: check that the base has the problem"));
        } else {
            let or = if now == Status::NotApplicable { "" } else { ", or a new row saying it was there before (› Found, not caused)" };
            problems.push(format!("{DOC}:{}: {change} without an exception the owner approved (› Exceptions){or}", row.line));
        }
    }
    (problems, let_through)
}

/// The checks a list like [`FAILURES`] names.
fn known_failures(list: &str) -> BTreeSet<&str> {
    list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

/// What the artifact checks found, held against the rows: what fails, and what is only said.
/// A `bad` passes only when its row is a FAIL and `failures` ([`FAILURES`]) lists that very check: a
/// row stands for several checks on several files, and a known one must not hide another.
///
/// `released` is for results of a release made before `text`: whether a check, as [`FAILURES`]
/// writes it, was known to fail when that release was made. Such a `bad` is a warning.
fn against(text: &str, failures: &str, results: &str, released: impl Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    let known = known_failures(failures);
    let status: BTreeMap<String, Status> = rows(text).0.into_iter().filter_map(|r| Some((r.id, r.status?))).collect();
    let (mut problems, mut notes) = (Vec::new(), Vec::new());
    let mut any = false;
    for line in results.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut words = line.splitn(3, ' ');
        let (id, found, what) = (words.next().unwrap_or_default(), words.next().unwrap_or_default(), words.next().unwrap_or_default());
        any = true;
        let check = format!("{id} {what}");
        let stated = status.get(id).copied();
        let excused = known.contains(check.as_str()) && stated == Some(Status::Fail);
        if found == "bad" && stated.is_some() && !excused && released(&check) {
            notes.push(format!("::warning::the release from before this change fails this; the next one must not: {check}"));
            continue;
        }
        match (stated, found) {
            (Some(Status::Fail), "bad") if !known.contains(check.as_str()) => {
                problems.push(format!("{id} is a FAIL in {DOC}, but not for this, which is new ({FAILURES}): {what}"));
            }
            (Some(was), "bad") if was != Status::Fail => problems.push(format!("{id} is {} in {DOC}, and the check says: {what}", was.word())),
            (Some(_), "ok") if known.contains(check.as_str()) => {
                notes.push(format!("::warning::{id} now passes, so take it out of {FAILURES}: {what}"));
            }
            (Some(_), "ok" | "bad") => notes.push(format!("{id} {found}: {what}")),
            _ => problems.push(format!("not a result: `{line}`")),
        }
    }
    if !any {
        problems.push("no results: the checks didn't run".into());
    }
    (problems, notes)
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").current_dir(root).args(args).output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The commit to compare with: where this branch left `rev`, so that what `rev` has gained since isn't
/// taken for something this branch lost. `rev` itself where git can't tell (a shallow clone).
fn branched_from(root: &Path, rev: &str) -> String {
    git(root, &["merge-base", rev, "HEAD"]).map(|out| out.trim().to_string()).ok().filter(|id| !id.is_empty()).unwrap_or_else(|| rev.to_string())
}

/// An error when `rev` is no commit here.
fn commit(root: &Path, rev: &str) -> Result<(), String> {
    git(root, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).map(|_| ()).map_err(|_| format!("no commit `{rev}`"))
}

/// Today's date (UTC), as the exceptions write theirs.
fn today() -> Result<String, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?;
    Ok(date(now.as_secs() / 86_400))
}

/// The date `days` after 1970-01-01.
fn date(days: u64) -> String {
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let (mut year, mut left) = (1970, days);
    while left >= if leap(year) { 366 } else { 365 } {
        left -= if leap(year) { 366 } else { 365 };
        year += 1;
    }
    let mut month = 1;
    for length in [31, if leap(year) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if left < length {
            break;
        }
        left -= length;
        month += 1;
    }
    format!("{year:04}-{month:02}-{:02}", left + 1)
}

pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    const USAGE: &str = "usage: cargo xtask baseline [--base <rev>] [--results <file> [--released <rev>]]";
    let (mut base, mut results, mut released) = (None, None, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let value = rest.next().ok_or(USAGE)?;
        match *arg {
            "--base" => base = Some(*value),
            "--results" => results = Some(*value),
            "--released" => released = Some(*value),
            _ => return Err(USAGE.into()),
        }
    }
    if released.is_some() && results.is_none() {
        return Err(USAGE.into());
    }
    let text = std::fs::read_to_string(root.join(DOC)).map_err(|e| format!("{DOC}: {e}"))?;
    let mut problems = check(&text);

    let mut sources = BTreeMap::new();
    for file in git(root, &["ls-files", "--cached", "--others", "--exclude-standard", "*.rs"])?.lines() {
        // (A file deleted and not yet committed is listed and can't be read.)
        if let Ok(source) = std::fs::read_to_string(root.join(file)) {
            sources.insert(file.to_string(), source);
        }
    }
    problems.extend(missing_evidence(&text, |p| root.join(p).exists(), &sources));
    // (`::warning::` shows on the pull request itself, beside a green check.)
    let today = today()?;
    expired(&text, &today).iter().for_each(|n| println!("::warning::{n}"));

    if let Some(rev) = base {
        // (A revision that isn't there is an error; a revision without the document has no rows.)
        commit(root, rev)?;
        let from = branched_from(root, rev);
        let old = git(root, &["show", &format!("{from}:{DOC}")]).unwrap_or_default();
        let (bad, let_through) = worse(&old, &text, &today);
        problems.extend(bad);
        let_through.iter().for_each(|n| println!("::warning::{n}"));
    }
    if let Some(file) = results {
        let found = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        let failures = std::fs::read_to_string(root.join(FAILURES)).map_err(|e| format!("{FAILURES}: {e}"))?;
        // What the release was known to fail: nothing without `--released`, and anything when the
        // release is from before there was a list.
        let then = match released {
            None => Some(String::new()),
            Some(rev) => {
                commit(root, rev)?;
                git(root, &["show", &format!("{rev}:{FAILURES}")]).ok()
            }
        };
        let (bad, notes) = against(&text, &failures, &found, |check| then.as_deref().is_none_or(|list| known_failures(list).contains(check)));
        problems.extend(bad);
        notes.iter().for_each(|n| println!("{n}"));
    }
    if problems.is_empty() {
        println!("baseline: {} requirements, each with one row, a status and evidence that is there", ids().len());
        return Ok(());
    }
    problems.iter().for_each(|p| eprintln!("{p}"));
    Err(format!("{} problem(s) in the security baseline ({DOC})", problems.len()))
}

#[cfg(test)]
#[path = "baseline_tests.rs"]
mod tests;

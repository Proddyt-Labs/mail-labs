// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo xtask workflows`: the shape of the GitHub workflows that keeps signing keys away from
//! anything compiled.
//!
//! A line-based reading of `.github/workflows/*.yml`, job by job (no YAML parser: the checks only
//! need to know which job a line belongs to). It fails when:
//!
//! - a job that holds signing material (a secret other than the few that aren't, `secrets:
//!   inherit`, `azure/login`, a keychain import, or the `release` environment) also runs cargo,
//!   rustup, rustc, trunk or cross, sets up a Rust toolchain, restores a cache, uses a local action
//!   (this check can't see into one; a reusable workflow under `.github/workflows/` is checked
//!   itself), runs a program built here (`target/…`, xtask, the MailCraft programs; the one
//!   exception is the Google Play uploader handed on by digest, run where the Play key is the only
//!   secret: [`UPLOADER_RUNS`]), calls a
//!   packaging script without the flags that keep it from building and from running what was
//!   built, or runs a script from inside `packaging/` that isn't one of the signing scripts;
//! - a workflow or job asks for `permissions: read-all` or `write-all`;
//! - `curl` runs without `--proto =https`.
//!
//! It also fails when a release could be signed or seen before the owner publishes it ([`gates`],
//! [`retention`]):
//!
//! - a tag starts a workflow (`tags:` or `tags-ignore:` under `on:`, the `create` event, or a
//!   `push` without `branches:`, which GitHub starts on every tag too);
//! - a job that holds signing material (or calls a reusable workflow with `sign:` other than
//!   `false`) doesn't run [`GATE`] as its first step after the checkout, with no `if:`, no
//!   `continue-on-error` and a shell that stops on a refusal ([`GATE_SHELLS`], its own or a
//!   `defaults:` one), after checkouts that take nothing from elsewhere (`repository:`, `ref:`,
//!   `path:`); sets `SIGN` (in any form) to anything but its own `inputs.sign`, or sets it without
//!   naming its environment only when it signs ([`SIGNED_ENVIRONMENT`]); or has a step that runs
//!   after a failure ([`AFTER_FAILURE`]) with a secret or a signing script;
//! - a job names its environment by any expression but [`SIGNED_ENVIRONMENT`];
//! - in a workflow that is started rather than only called, such a job doesn't wait for the
//!   `version` job ([`RELEASE_RUN`]), the workflow can be started by anything but
//!   `workflow_dispatch`, or the `version` job doesn't run the gate, check `ci-ok` (CI's own, with
//!   no `||` or `set +e`) and say `release=` last;
//! - a workflow that makes a GitHub release doesn't delete the run's artifacts in that job, or
//!   gives `actions: write` to any other job;
//! - an artifact uploaded on the way to a release isn't kept for [`RETENTION`] days;
//! - a script the macOS runner runs (`packaging/ci`, `packaging/macos`, `packaging/env.sh`) needs
//!   Bash 4 ([`bash3`]): that runner's `bash` is 3.2.
//!
//! Comments are ignored, so a comment may say what a job doesn't do.

use std::path::Path;

/// Secrets that aren't signing material: the token every job has, and the Google desktop client,
/// which is compiled into the programs anyway (`.github/workflows/package.yml`).
const NOT_SIGNING: &[&str] = &["GITHUB_TOKEN", "MAILCRAFT_GOOGLE_CLIENT_ID", "MAILCRAFT_GOOGLE_CLIENT_SECRET"];

/// Secrets that are no part of a release, so a job holding one needs no release gate: the
/// coverage service's upload token. Every other secret is taken for a release's.
const NOT_RELEASE: &[&str] = &["CODECOV_TOKEN"];

/// What gives a job signing material, besides a secret and the `release` environment.
const KEYED: &[(&str, &str)] = &[
    ("secrets: inherit", "inherits every secret"),
    ("azure/login", "signs in to Azure"),
    ("import-cert.sh", "imports a signing certificate into a keychain"),
    ("security import", "imports into a keychain"),
    ("create-keychain", "makes a keychain"),
    ("import-codesign-certs", "imports a signing certificate into a keychain"),
];

/// The one secret a job may hold and still run a program built here: the Play service account's
/// key, in the job that runs our Google Play uploader, which a job without secrets built and handed
/// on by digest (`.github/workflows/android.yml`, docs/releasing.md). These commands, exactly, and
/// nothing else built: cargo, a toolchain and every other program stay refused there too.
const PLAY_SECRET: &str = "PLAY_SERVICE_ACCOUNT_JSON";
/// The uploader's commands, word for word: the program at exactly this path (or `./` and this
/// path) and exactly this subcommand. A word is what stands between spaces, so `/tmp/uploader/xtask`
/// or `play-upload-other` is another word and stays refused.
const UPLOADER_RUNS: &[&[&str]] = &[&["chmod", "+x", UPLOADER], &[UPLOADER, "play-upload"]];
const UPLOADER: &str = "uploader/xtask";

/// Commands that compile or set up a compiler.
const BUILD_WORDS: &[&str] = &["cargo", "rustup", "rustc", "trunk", "cross"];

/// What sets up Rust or runs a program built here.
const BUILT: &[&str] = &[
    "dtolnay/rust-toolchain",
    "actions-rs/",
    "rust-cache",
    "target/",
    "target\\",
    "xtask",
    "mailcraft-cli",
    "mailcraft.exe",
    "/release/mailcraft",
    "MacOS/MailCraft",
    "xvfb-run",
    "actions/cache",
];

/// The scripts a job with signing material may run from inside `packaging/` (`./<script>` with a
/// `working-directory:` there).
const SIGNING_SCRIPTS: &[&str] = &["sign-sums.sh", "handoff.sh", "import-cert.sh", "sign.ps1", "package.ps1", "package.sh"];

/// The script every job that holds signing material runs first after its checkout: it stops the
/// job unless the run is a release started by hand on `main` by someone on the allow-list.
const GATE: &str = "packaging/ci/release-gate.sh";
/// The condition a keyed job of a started workflow waits for: the `version` job's word, given last
/// and only when every check of the run passed, that this is a release run.
const RELEASE_RUN: &str = "needs.version.outputs.release == 'true'";
/// How long an artifact on the way to a release is kept: a day on a release run, three on a test
/// build. The draft job deletes a release run's sooner.
const RETENTION: &str = "${{ github.event.inputs.kind == 'release' && 1 || 3 }}";
/// The one environment a job may name by an expression: `release` only when it signs, so a test
/// build (`sign: false`) names none and gets none of its secrets.
const SIGNED_ENVIRONMENT: &str = "${{ inputs.sign && 'release' || '' }}";
/// The shells the gate may run in: both stop the step when the script fails.
const GATE_SHELLS: &[&str] = &["bash", "pwsh"];
/// Step conditions that run a step after an earlier one failed: after the gate refused.
const AFTER_FAILURE: &[&str] = &["always()", "failure()", "cancelled()"];

/// Every problem in the workflows under `root`, or `Ok` when there is none.
pub fn run(root: &Path) -> Result<(), String> {
    let dir = root.join(".github").join("workflows");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".yml") || n.ends_with(".yaml"))
        .collect();
    names.sort();
    let mut problems = Vec::new();
    let mut texts = Vec::new();
    for name in &names {
        let path = dir.join(name);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file = format!(".github/workflows/{name}");
        problems.extend(check(&file, &text));
        problems.extend(gates(&file, &text));
        texts.push((name.clone(), text));
    }
    for name in release_path(&texts) {
        if let Some((_, text)) = texts.iter().find(|(n, _)| *n == name) {
            problems.extend(retention(&format!(".github/workflows/{name}"), text));
        }
    }
    // The scripts the macOS runner runs, under its Bash 3.2.
    let mut scripts = vec!["packaging/env.sh".to_string()];
    for dir in ["packaging/ci", "packaging/macos"] {
        let path = root.join(dir);
        let mut found: Vec<String> = std::fs::read_dir(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".sh"))
            .map(|n| format!("{dir}/{n}"))
            .collect();
        found.sort();
        scripts.extend(found);
    }
    for script in &scripts {
        let path = root.join(script);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        problems.extend(bash3(script, &text));
    }
    if problems.is_empty() {
        println!(
            "workflows: {} files, no job that signs builds or runs what was built, and no release signs or lingers before it is published",
            names.len()
        );
        Ok(())
    } else {
        for p in &problems {
            eprintln!("{p}");
        }
        Err(format!("{} problem(s) in the workflows (docs/releasing.md)", problems.len()))
    }
}

/// A line of a workflow without its comment: its number (from 1), its indentation and its code.
struct Line<'a> {
    number: usize,
    indent: usize,
    code: &'a str,
}

/// The lines of a workflow, comments taken out.
fn parse(text: &str) -> Vec<Line<'_>> {
    text.lines()
        .enumerate()
        .map(|(i, raw)| {
            let code = strip_comment(raw);
            Line { number: i + 1, indent: raw.len() - raw.trim_start().len(), code: code.trim_end() }
        })
        .collect()
}

/// The problems in one workflow file, each as `file:line: what`.
pub fn check(file: &str, text: &str) -> Vec<String> {
    let lines = parse(text);
    let mut problems = Vec::new();

    for l in &lines {
        let code = l.code.trim();
        if let Some(value) = code.strip_prefix("permissions:") {
            let value = value.trim().trim_matches(|c| c == '\'' || c == '"');
            if value == "read-all" || value == "write-all" {
                problems.push(format!("{file}:{}: `permissions: {value}`: name the permissions the jobs need", l.number));
            }
        }
    }
    for (number, command) in commands(&lines) {
        if runs_curl_without_https_only(&command) {
            problems.push(format!("{file}:{number}: curl without `--proto =https` (and `--proto-redir =https`)"));
        }
    }

    let jobs_at = lines.iter().position(|l| l.indent == 0 && l.code.trim() == "jobs:");
    let Some(jobs_at) = jobs_at else {
        return problems;
    };
    let (top, rest) = lines.split_at(jobs_at);
    let rest = rest.get(1..).unwrap_or_default();
    let workflow_keyed = keyed(top);
    for (name, job) in jobs(rest) {
        let why = workflow_keyed.clone().or_else(|| keyed(job));
        let Some((at, why)) = why else {
            continue;
        };
        let play_only = workflow_keyed.is_none() && holds_only_the_play_key(job);
        let mut found = Vec::new();
        for (number, mut command) in commands(job) {
            if play_only {
                command = without_uploader_runs(&command);
            }
            if let Some(what) = builds_or_runs(&command) {
                found.push((number, what));
            }
        }
        for step in steps(job) {
            found.extend(packaging_scripts(step));
        }
        found.sort();
        for (number, what) in found {
            problems.push(format!(
                "{file}:{number}: job `{name}` {why} (line {at}) and {what}: build in a job without signing material and hand the files on by digest"
            ));
        }
    }
    problems
}

/// The steps of a job: the items under its `steps:`.
fn steps<'a, 'b>(job: &'b [Line<'a>]) -> Vec<&'b [Line<'a>]> {
    let Some(at) = job.iter().position(|l| l.code.trim() == "steps:") else {
        return Vec::new();
    };
    let below = job.get(at + 1..).unwrap_or_default();
    let Some(indent) = below.iter().find(|l| !l.code.trim().is_empty()).map(|l| l.indent) else {
        return Vec::new();
    };
    let end = below.iter().position(|l| !l.code.trim().is_empty() && l.indent < indent).unwrap_or(below.len());
    let below = below.get(..end).unwrap_or_default();
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, l) in below.iter().enumerate() {
        if l.indent == indent
            && l.code.trim().starts_with('-')
            && let Some(s) = start.replace(i)
        {
            out.push(below.get(s..i).unwrap_or_default());
        }
    }
    if let Some(s) = start {
        out.push(below.get(s..).unwrap_or_default());
    }
    out
}

/// In a step that works inside `packaging/`, every `./<script>` that isn't a signing script.
fn packaging_scripts(step: &[Line]) -> Vec<(usize, String)> {
    let inside = step.iter().any(|l| {
        let code = l.code.trim();
        let code = code.strip_prefix("- ").unwrap_or(code);
        code.strip_prefix("working-directory:").is_some_and(|v| v.contains("packaging"))
    });
    if !inside {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (number, command) in commands(step) {
        let unquoted: String = command.chars().filter(|c| *c != '\'' && *c != '"').collect();
        for word in unquoted.split_whitespace().filter(|w| w.starts_with("./")) {
            let script = word.rsplit(['/', '\\']).next().unwrap_or_default();
            if !script.is_empty() && !SIGNING_SCRIPTS.contains(&script) {
                out.push((number, format!("runs `{word}` inside packaging/, which isn't one of the signing scripts")));
            }
        }
    }
    out
}

/// `raw` up to its comment (`#` at the start or after a space).
fn strip_comment(raw: &str) -> &str {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('#') {
        return "";
    }
    match raw.find(" #") {
        Some(i) => raw.get(..i).unwrap_or(raw),
        None => raw,
    }
}

/// The jobs under `jobs:`: each name with its lines.
fn jobs<'a, 'b>(lines: &'b [Line<'a>]) -> Vec<(&'a str, &'b [Line<'a>])> {
    let Some(indent) = lines.iter().find(|l| !l.code.trim().is_empty()).map(|l| l.indent) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut start: Option<(usize, &str)> = None;
    for (i, l) in lines.iter().enumerate() {
        let code = l.code.trim();
        if code.is_empty() {
            continue;
        }
        let header = l.indent == indent && code.ends_with(':');
        if l.indent < indent || header {
            if let Some((s, name)) = start.take() {
                out.push((name, lines.get(s..i).unwrap_or_default()));
            }
            if l.indent < indent {
                return out;
            }
            start = Some((i, code.trim_end_matches(':')));
        }
    }
    if let Some((s, name)) = start {
        out.push((name, lines.get(s..).unwrap_or_default()));
    }
    out
}

/// Whether these lines give a job signing material: where, and how.
fn keyed(lines: &[Line]) -> Option<(usize, String)> {
    keyed_except(lines, &[])
}

/// Whether these lines give a job a release's signing material: as [`keyed`], but a secret in
/// [`NOT_RELEASE`] doesn't count.
fn release_keyed(lines: &[Line]) -> Option<(usize, String)> {
    keyed_except(lines, NOT_RELEASE)
}

/// As [`keyed`], with the secrets in `skip` left out.
fn keyed_except(lines: &[Line], skip: &[&str]) -> Option<(usize, String)> {
    for (i, l) in lines.iter().enumerate() {
        let code = l.code.trim();
        if let Some(secret) = signing_secrets(code).into_iter().find(|s| !skip.contains(&s.as_str())) {
            return Some((l.number, format!("has the secret {secret}")));
        }
        if let Some((_, why)) = KEYED.iter().find(|(needle, _)| code.contains(needle)) {
            return Some((l.number, (*why).to_string()));
        }
        if let Some(value) = code.strip_prefix("environment:").or_else(|| code.strip_prefix("- environment:")) {
            // `release`, or an expression, which could name it (or any other environment).
            let names = |v: &str| v.contains("release") || v.contains("${{");
            let mut named = names(value);
            if value.trim().is_empty() {
                // `environment:` with `name: release` (and maybe `url:`) under it.
                named = lines
                    .iter()
                    .skip(i + 1)
                    .take_while(|n| n.code.trim().is_empty() || n.indent > l.indent)
                    .any(|n| n.code.trim().strip_prefix("name:").is_some_and(names));
            }
            if named {
                return Some((l.number, "runs in the `release` environment".to_string()));
            }
        }
    }
    None
}

/// Whether the job's only signing material is [`PLAY_SECRET`] (and the `release` environment that
/// holds it): no other secret, nothing of [`KEYED`].
fn holds_only_the_play_key(job: &[Line]) -> bool {
    job.iter().all(|l| {
        let code = l.code.trim();
        !KEYED.iter().any(|(needle, _)| code.contains(needle)) && signing_secrets(code).iter().all(|s| s == PLAY_SECRET)
    })
}

/// Every secret on the line that is signing material, in order.
fn signing_secrets(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = code;
    while let Some(at) = rest.find("secrets") {
        let after = rest.get(at + "secrets".len()..).unwrap_or_default();
        let before = rest.get(..at).and_then(|b| b.chars().last());
        rest = after;
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        if let Some(name) = after.strip_prefix('.') {
            let name: String = name.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !name.is_empty() && !NOT_SIGNING.contains(&name.as_str()) {
                found.push(name);
            }
        } else if after.starts_with('[') {
            found.push("secrets[…]".to_string());
        } else if after.trim_start().starts_with(')') || before == Some('(') {
            // `toJSON(secrets)` and the like: every secret at once.
            found.push("context, all of them".to_string());
        }
    }
    found
}

/// The lines as commands: a line ending in `\` is joined to the next, with the first one's number.
fn commands(lines: &[Line]) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut open = false;
    for l in lines {
        let code = l.code.trim();
        if code.is_empty() {
            continue;
        }
        let (body, continues) = match code.strip_suffix('\\') {
            Some(body) => (body, true),
            None => (code, false),
        };
        match out.last_mut() {
            Some((_, joined)) if open => {
                joined.push(' ');
                joined.push_str(body);
            }
            _ => out.push((l.number, body.to_string())),
        }
        open = continues;
    }
    out
}

/// The command with each whole-word run of the uploader ([`UPLOADER_RUNS`]) taken out, for the
/// other checks to read what is left. Words are split at white space and compared whole, so
/// nothing that merely contains the uploader's path or subcommand is taken out.
fn without_uploader_runs(command: &str) -> String {
    let words: Vec<&str> = command.split_whitespace().collect();
    let same = |word: &str, want: &str| word == want || (want == UPLOADER && word.strip_prefix("./") == Some(UPLOADER));
    let mut kept = Vec::with_capacity(words.len());
    let mut at = 0;
    while let Some(word) = words.get(at) {
        let run =
            UPLOADER_RUNS.iter().find(|run| words.get(at..at + run.len()).is_some_and(|got| got.iter().zip(run.iter()).all(|(g, w)| same(g, w))));
        match run {
            Some(run) => at += run.len(),
            None => {
                kept.push(*word);
                at += 1;
            }
        }
    }
    kept.join(" ")
}

/// What in this command compiles or runs a built program, if anything.
fn builds_or_runs(command: &str) -> Option<String> {
    for word in BUILD_WORDS {
        if has_word(command, word) {
            return Some(format!("runs `{word}`"));
        }
    }
    if let Some(what) = BUILT.iter().find(|b| command.contains(*b)) {
        return Some(format!("sets up Rust, restores a cache or runs what was built (`{what}`)"));
    }
    if let Some(at) = command.find("uses: ./") {
        // A reusable workflow of this repository is checked itself; a local action is not.
        let target = command.get(at + "uses: ".len()..).unwrap_or_default();
        let checked_too = target.starts_with("./.github/workflows/") && (target.ends_with(".yml") || target.ends_with(".yaml"));
        if !checked_too {
            return Some("uses a local action, which this check can't read".to_string());
        }
    }
    if command.contains("package.ps1") && !(command.contains("-SkipBuild") && command.contains("-NoRun")) {
        return Some("calls package.ps1 without -SkipBuild -NoRun".to_string());
    }
    if command.contains("package.sh") && !(command.contains("--skip-build") && command.contains("--no-run")) {
        return Some("calls a package.sh without --skip-build --no-run".to_string());
    }
    None
}

/// Whether `word` stands on its own in `text` (not part of a longer name, a path or a variable).
fn has_word(text: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|t| t.find(word)) {
        let start = from + at;
        let end = start + word.len();
        let before = text.get(..start).and_then(|t| t.chars().last());
        // `cargo.exe` is still cargo, and so is `/usr/bin/cargo`.
        let rest = text.get(end..).unwrap_or_default();
        let after = rest.strip_prefix(".exe").unwrap_or(rest).chars().next();
        let edge = |c: Option<char>, path: bool| {
            c.is_none_or(|c| (path && matches!(c, '/' | '\\')) || !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\' | '$')))
        };
        if edge(before, true) && edge(after, false) {
            return true;
        }
        from = end;
    }
    false
}

/// Whether the command runs curl (as a command, not a package name) without HTTPS-only.
fn runs_curl_without_https_only(command: &str) -> bool {
    let unquoted: String = command.chars().filter(|c| *c != '\'' && *c != '"').collect();
    let segments = unquoted.split(['|', ';', '&', '(', ')', '`', '{', '}']);
    for segment in segments {
        let mut words = segment.split_whitespace().skip_while(|w| {
            w.ends_with(':')
                || *w == "-"
                || w.contains('=') && !w.starts_with('-')
                || matches!(*w, "sudo" | "exec" | "time" | "if" | "then" | "do" | "else" | "!" | "$" | "command")
        });
        let Some(first) = words.next() else {
            continue;
        };
        if first == "curl" || first.ends_with("/curl") {
            let rest: Vec<&str> = words.collect();
            let https_only =
                rest.windows(2).any(|w| w.first() == Some(&"--proto") && w.get(1) == Some(&"=https")) || rest.contains(&"--proto==https");
            if !https_only {
                return true;
            }
        }
    }
    false
}

/// The workflow's lines above `jobs:` and its jobs.
fn split_jobs<'a, 'b>(lines: &'b [Line<'a>]) -> (&'b [Line<'a>], Vec<(&'a str, &'b [Line<'a>])>) {
    match lines.iter().position(|l| l.indent == 0 && l.code.trim() == "jobs:") {
        Some(at) => (lines.get(..at).unwrap_or_default(), jobs(lines.get(at + 1..).unwrap_or_default())),
        None => (lines, Vec::new()),
    }
}

/// The `on:` block: its own line and every line under it.
fn on_block<'a, 'b>(top: &'b [Line<'a>]) -> &'b [Line<'a>] {
    let Some(at) = top.iter().position(|l| l.indent == 0 && ["on:", "\"on\":", "'on':"].iter().any(|k| l.code.trim().starts_with(k))) else {
        return &[];
    };
    let below = top.get(at + 1..).unwrap_or_default();
    let end = below.iter().position(|l| !l.code.trim().is_empty() && l.indent == 0).unwrap_or(below.len());
    top.get(at..at + 1 + end).unwrap_or_default()
}

/// The events that start the workflow, with the line each is named on.
fn triggers(block: &[Line]) -> Vec<(usize, String)> {
    let Some(first) = block.first() else {
        return Vec::new();
    };
    let inline = first.code.split_once(':').map(|(_, v)| v.trim()).unwrap_or_default();
    if !inline.is_empty() {
        // `on: push`, `on: [push, create]` or `on: { push: …, workflow_dispatch: { inputs: … } }`:
        // the names at the top level of the list or map, not what is nested in them.
        let mut out = Vec::new();
        let (mut depth, mut word, mut in_value) = (0usize, String::new(), false);
        let top = usize::from(inline.starts_with(['[', '{']));
        for c in inline.chars().chain([',']) {
            if c.is_ascii_alphanumeric() || c == '_' {
                word.push(c);
                continue;
            }
            // A name ends here: an event when it stands at the top level, and not as a value.
            let name = std::mem::take(&mut word);
            if !name.is_empty() && depth == top && !in_value {
                out.push((first.number, name));
            }
            match c {
                '[' | '{' => depth += 1,
                ']' | '}' => depth = depth.saturating_sub(1),
                ':' if depth == top => in_value = true,
                ',' if depth == top => in_value = false,
                _ => {}
            }
        }
        out.dedup();
        return out;
    }
    let below = block.get(1..).unwrap_or_default();
    let Some(indent) = below.iter().find(|l| !l.code.trim().is_empty()).map(|l| l.indent) else {
        return Vec::new();
    };
    below
        .iter()
        .filter(|l| l.indent == indent && !l.code.trim().is_empty())
        .map(|l| {
            let code = l.code.trim();
            let code = code.strip_prefix("- ").unwrap_or(code);
            (l.number, code.split(':').next().unwrap_or_default().trim().trim_matches(['"', '\'']).to_string())
        })
        .collect()
}

/// Whether `key` stands in `code` as a YAML key (`key:`, quoted or not, at the start or after `{`,
/// `,` or a space), not inside another word or a value.
fn has_key(code: &str, key: &str) -> bool {
    let code: String = code.chars().filter(|c| *c != '"' && *c != '\'').collect();
    let want = format!("{key}:");
    let mut from = 0;
    while let Some(at) = code.get(from..).and_then(|c| c.find(&want)).map(|a| a + from) {
        let before = code.get(..at).and_then(|b| b.chars().last());
        if before.is_none_or(|c| matches!(c, ' ' | '{' | ',')) {
            return true;
        }
        from = at + 1;
    }
    false
}

/// The lines that can hold `push`'s filters: the `on:` line itself (an inline map) and every line
/// under `push:`. A `workflow_dispatch` input that happens to be called `tags` is not one.
fn push_filters<'a, 'b>(block: &'b [Line<'a>]) -> Vec<&'b Line<'a>> {
    let mut out: Vec<&Line> = Vec::new();
    if let Some(first) = block.first()
        && first.code.contains("push")
    {
        out.push(first);
    }
    if let Some(at) = block
        .iter()
        .position(|l| l.code.trim().strip_prefix("- ").unwrap_or(l.code.trim()).trim_matches(['"', '\'']).starts_with("push") && l.code.contains(':'))
        && let Some(push) = block.get(at)
    {
        out.push(push);
        out.extend(block.get(at + 1..).unwrap_or_default().iter().take_while(|l| l.code.trim().is_empty() || l.indent > push.indent));
    }
    out
}

/// Whether the `on:` block's `push:` names its branches, which keeps tags from starting it.
fn push_has_branches(block: &[Line]) -> bool {
    // `on: { push: { branches: [main] }, … }`: the map that follows `push:` on the `on:` line.
    if let Some(first) = block.first()
        && let Some(at) = first.code.find("push:")
    {
        let after = first.code.get(at + "push:".len()..).unwrap_or_default().trim_start();
        if !after.starts_with('{') {
            return false;
        }
        let mut depth = 0usize;
        for (i, c) in after.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return after.get(..i).is_some_and(|m| has_key(m, "branches") || has_key(m, "branches-ignore"));
                    }
                }
                _ => {}
            }
        }
        return false;
    }
    let Some(at) = block.iter().position(|l| l.code.trim().strip_prefix("- ").unwrap_or(l.code.trim()).starts_with("push:")) else {
        // `on: push` or `on: [push]`: no filter at all.
        return false;
    };
    let Some(push) = block.get(at) else {
        return false;
    };
    let inline = push.code.trim().strip_prefix("push:").unwrap_or_default();
    if has_key(inline, "branches") || has_key(inline, "branches-ignore") {
        return true;
    }
    block
        .get(at + 1..)
        .unwrap_or_default()
        .iter()
        .take_while(|l| l.code.trim().is_empty() || l.indent > push.indent)
        .any(|l| l.code.trim().starts_with("branches:") || l.code.trim().starts_with("branches-ignore:"))
}

/// A job-level key's value, with every deeper line under it joined on: its line and the value.
fn job_value(job: &[Line], key: &str) -> Option<(usize, String)> {
    let below = job.get(1..)?;
    let indent = below.iter().find(|l| !l.code.trim().is_empty())?.indent;
    let at = below.iter().position(|l| l.indent == indent && l.code.trim().strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let first = below.get(at)?;
    let mut value = first.code.trim().get(key.len() + 1..).unwrap_or_default().trim().to_string();
    for l in below.get(at + 1..).unwrap_or_default() {
        if l.code.trim().is_empty() {
            continue;
        }
        if l.indent <= indent {
            break;
        }
        value.push(' ');
        value.push_str(l.code.trim());
    }
    Some((first.number, value))
}

/// The jobs a job `needs:`.
fn needs(job: &[Line]) -> Vec<String> {
    let Some((_, value)) = job_value(job, "needs") else {
        return Vec::new();
    };
    value
        .split(|c: char| matches!(c, '[' | ']' | ',') || c.is_whitespace())
        .filter(|w| !w.is_empty() && *w != "-")
        .map(|w| w.trim_matches(|c| c == '\'' || c == '"').to_string())
        .collect()
}

/// Whether the job calls a reusable workflow and asks it to sign (`sign:` anything but `false`).
fn asks_to_sign(job: &[Line]) -> Option<usize> {
    job_value(job, "uses")?;
    let (_, with) = job_value(job, "with")?;
    let at = with.find("sign:")?;
    let before = with.get(..at).and_then(|b| b.chars().last());
    if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    let value = with.get(at + "sign:".len()..).unwrap_or_default().split_whitespace().next().unwrap_or_default();
    if value.trim_end_matches([',', '}']) == "false" {
        return None;
    }
    // The `sign:` line, or the `with:` line of an inline map.
    job.iter().find(|l| l.code.trim().starts_with("sign:")).map(|l| l.number).or_else(|| job_value(job, "with").map(|(n, _)| n))
}

/// Whether the expression lets the job run only when `want` holds: `want` is one of its `&&`
/// terms at the top level (not inside parentheses, which a `!` could turn around) and nothing is
/// `||`-ed anywhere in it.
fn requires(expr: &str, want: &str) -> bool {
    let expr = expr.trim();
    let expr = ['"', '\''].iter().find_map(|q| expr.strip_prefix(*q).and_then(|e| e.strip_suffix(*q))).unwrap_or(expr).trim();
    let expr = expr.strip_prefix("${{").and_then(|e| e.strip_suffix("}}")).unwrap_or(expr);
    if expr.contains("||") {
        return false;
    }
    let mut terms = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    let bytes = expr.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b'&' if depth == 0 && bytes.get(i + 1) == Some(&b'&') => {
                terms.push(expr.get(start..i).unwrap_or_default());
                start = i + 2;
            }
            _ => {}
        }
    }
    terms.push(expr.get(start..).unwrap_or_default());
    terms.iter().any(|term| term.trim() == want)
}

/// A step's key, at the step's own level (`- key:` or `key:`).
fn step_has(step: &[Line], key: &str) -> Option<String> {
    let indent = step.first()?.indent + 2;
    step.iter().enumerate().find_map(|(i, l)| {
        let code = l.code.trim();
        let code = if i == 0 {
            code.strip_prefix("- ")?
        } else if l.indent == indent {
            code
        } else {
            return None;
        };
        code.strip_prefix(key).and_then(|r| r.strip_prefix(':')).map(|v| v.trim().to_string())
    })
}

/// Whether the step runs the release gate: a command of its `run:` that is the script itself, or
/// `bash` with it, not a line that merely names it.
fn runs_gate(step: &[Line]) -> bool {
    // The gate alone: anything after it in the same step could hide its refusal.
    let run = step_run(step);
    run.len() == 1
        && run.iter().any(|c| {
            let mut words = c.split_whitespace();
            let first = words.next().unwrap_or_default();
            let script = if first == "bash" { words.next().unwrap_or_default() } else { first };
            (script == GATE || script.strip_prefix("./") == Some(GATE)) && words.next().is_none()
        })
}

/// The commands of a step's `run:` (its own line, or the block under `run: |`), and nothing else
/// of the step: not its `name:`, `env:` or `with:`.
fn step_run(step: &[Line]) -> Vec<String> {
    let Some(first) = step.first() else {
        return Vec::new();
    };
    let key_indent = first.indent + 2;
    let at = step.iter().enumerate().position(|(i, l)| {
        let code = l.code.trim();
        let code = if i == 0 { code.strip_prefix("- ").unwrap_or(code) } else { code };
        (i == 0 || l.indent == key_indent) && code.starts_with("run:")
    });
    let Some(run) = at.and_then(|at| step.get(at)) else {
        return Vec::new();
    };
    let code = run.code.trim();
    let value = code.strip_prefix("- ").unwrap_or(code).strip_prefix("run:").unwrap_or_default().trim();
    let base = if at == Some(0) { key_indent } else { run.indent };
    let below: Vec<&Line> = step.iter().skip(at.unwrap_or(0) + 1).take_while(|l| l.code.trim().is_empty() || l.indent > base).collect();
    if value.starts_with(['|', '>']) {
        let lines: Vec<Line> = below.iter().map(|l| Line { number: l.number, indent: l.indent, code: l.code }).collect();
        commands(&lines).into_iter().map(|(_, c)| c).collect()
    } else {
        vec![value.to_string()]
    }
}

/// A step's input under `with:` (not a key of the same name under `env:` or anywhere else).
fn step_with(step: &[Line], key: &str) -> Option<String> {
    let at = step.iter().position(|l| {
        let code = l.code.trim();
        code.strip_prefix("- ").unwrap_or(code).starts_with("with:")
    })?;
    let with = step.get(at)?;
    let inline = with.code.trim().strip_prefix("- ").unwrap_or(with.code.trim()).strip_prefix("with:").unwrap_or_default().trim();
    if inline.starts_with('{') {
        return inline
            .trim_matches(['{', '}'])
            .split(',')
            .find_map(|kv| kv.trim().strip_prefix(key)?.strip_prefix(':').map(|v| v.trim().to_string()));
    }
    let key_indent = step.get(at + 1..)?.iter().find(|l| !l.code.trim().is_empty())?.indent;
    if key_indent <= with.indent {
        return None;
    }
    step.get(at + 1..)?
        .iter()
        .take_while(|l| l.code.trim().is_empty() || l.indent > with.indent)
        .filter(|l| l.indent == key_indent)
        .find_map(|l| l.code.trim().strip_prefix(key)?.strip_prefix(':').map(|v| v.trim().to_string()))
}

/// Whether the line gives `actions: write`, as a key of its own or in an inline map.
fn writes_actions(code: &str) -> bool {
    let code: String = code.chars().filter(|c| *c != '"' && *c != '\'').collect();
    let code = code.as_str();
    let mut from = 0;
    while let Some(at) = code.get(from..).and_then(|c| c.find("actions:")).map(|a| a + from) {
        let before = code.get(..at).and_then(|b| b.chars().last());
        let value = code.get(at + "actions:".len()..).unwrap_or_default().trim_start();
        if before.is_none_or(|c| matches!(c, ' ' | '{' | ',')) && value.trim_start_matches(['"', '\'']).starts_with("write") {
            return true;
        }
        from = at + 1;
    }
    false
}

/// A top-level key's value (`env:`, `defaults:`), with every line under it joined on.
fn top_value(top: &[Line], key: &str) -> Option<(usize, String)> {
    let at = top.iter().position(|l| l.indent == 0 && l.code.trim().strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let first = top.get(at)?;
    let mut value = first.code.trim().get(key.len() + 1..).unwrap_or_default().trim().to_string();
    for l in top.get(at + 1..).unwrap_or_default().iter().take_while(|l| l.code.trim().is_empty() || l.indent > 0) {
        if !l.code.trim().is_empty() {
            value.push(' ');
            value.push_str(l.code.trim());
        }
    }
    Some((first.number, value))
}

/// The entries of an inline map's inside (`a: b, c: d`), split at the commas of the map itself,
/// not those inside `${{ … }}` or quotes.
fn map_parts(inner: &str) -> Vec<&str> {
    let (mut depth, mut quote, mut start) = (0usize, None::<char>, 0usize);
    let mut parts = Vec::new();
    for (at, c) in inner.char_indices() {
        match c {
            '"' | '\'' if quote == Some(c) => quote = None,
            '"' | '\'' if quote.is_none() => quote = Some(c),
            '{' if quote.is_none() => depth += 1,
            '}' if quote.is_none() => depth = depth.saturating_sub(1),
            ',' if quote.is_none() && depth == 0 => {
                parts.push(inner.get(start..at).unwrap_or_default());
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(inner.get(start..).unwrap_or_default());
    parts
}

/// The job's environment name, not its `url:`: `environment: x`, `{ name: x, url: … }` or the
/// `name:` under it. A map without a `name:` gives the whole value, to be checked as it is.
fn environment_name(job: &[Line]) -> Option<(usize, String)> {
    let (number, value) = job_value(job, "environment")?;
    let name_of = |code: &str| {
        let (key, v) = code.trim().split_once(':')?;
        (key.trim().trim_matches(['"', '\'']) == "name").then(|| v.trim().to_string())
    };
    let at = job.iter().position(|l| l.number == number)?;
    let head = job.get(at)?;
    let found = if head.code.trim().strip_prefix("environment:").is_some_and(|v| v.trim().is_empty()) {
        let below = job.get(at + 1..).unwrap_or_default();
        below.iter().filter(|l| !l.code.trim().is_empty()).take_while(|l| l.indent > head.indent).find_map(|l| name_of(l.code))
    } else {
        let value = value.trim();
        match value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
            Some(inner) => map_parts(inner).into_iter().find_map(name_of),
            None => return Some((number, value.to_string())),
        }
    };
    Some((number, found.unwrap_or(value)))
}

/// Every `KEY: value` set under an `env:` in these lines, in a block or an inline map: its line,
/// its key (unquoted) and its value (unquoted); an environment that is a whole expression is key `*`.
fn env_entries(lines: &[Line]) -> Vec<(usize, String, String)> {
    let unquote = |v: &str| v.trim().trim_matches(['"', '\'']).trim().to_string();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let code = l.code.trim();
        let code = code.strip_prefix("- ").unwrap_or(code).trim_start();
        let Some(rest) = ["env:", "\"env\":", "'env':"].iter().find_map(|k| code.strip_prefix(k)) else {
            continue;
        };
        let rest = rest.trim();
        if let Some(inner) = rest.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
            for part in map_parts(inner) {
                if let Some((k, v)) = part.split_once(':') {
                    out.push((l.number, unquote(k), unquote(v)));
                }
            }
        } else if rest.contains("${{") {
            // A whole environment from an expression could hold any name: `*`.
            out.push((l.number, "*".to_string(), unquote(rest)));
        } else if rest.is_empty() {
            let below: Vec<&Line> = lines
                .iter()
                .skip(i + 1)
                .take_while(|n| n.code.trim().is_empty() || n.indent > l.indent)
                .filter(|n| !n.code.trim().is_empty())
                .collect();
            let Some(indent) = below.first().map(|n| n.indent) else {
                continue;
            };
            for n in below.iter().filter(|n| n.indent == indent) {
                if let Some((k, v)) = n.code.trim().split_once(':') {
                    out.push((n.number, unquote(k), unquote(v)));
                }
            }
        }
    }
    out
}

/// Every `shell:` value in a `defaults:` value.
fn shells(defaults: &str) -> Vec<String> {
    let defaults: String = defaults.chars().filter(|c| *c != '"' && *c != '\'').collect();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = defaults.get(from..).and_then(|d| d.find("shell:")).map(|a| a + from) {
        from = at + 1;
        let value = defaults.get(at + "shell:".len()..).unwrap_or_default().split_whitespace().next().unwrap_or_default();
        out.push(value.trim_end_matches([',', '}']).to_string());
    }
    out
}

/// Whether the command makes a GitHub release: `gh release create`, or a POST to `…/releases`,
/// read after shell quoting: `-X POST`, `--method=post`, or no method with fields or `--input`
/// (gh's default is POST then).
fn makes_release(command: &str) -> bool {
    if command.contains("gh release create") {
        return true;
    }
    let Some(at) = command.find("gh api") else {
        return false;
    };
    let words: Vec<String> = command.get(at + "gh api".len()..).unwrap_or_default().split_whitespace().map(|w| w.replace(['"', '\''], "")).collect();
    let endpoint = words.iter().any(|w| {
        let path = w.trim_end_matches([')', ';']).split('?').next().unwrap_or_default();
        path.ends_with("/releases") || path == "releases"
    });
    let mut method = None;
    for (i, w) in words.iter().enumerate() {
        let given = match w.as_str() {
            "-X" | "--method" => words.get(i + 1).map(String::as_str),
            _ => w.strip_prefix("--method=").or_else(|| w.strip_prefix("-X")).filter(|m| !m.is_empty()),
        };
        if let Some(m) = given {
            method = Some(m.to_ascii_uppercase());
        }
    }
    let fields = words.iter().any(|w| ["-f", "-F", "--field", "--raw-field", "--input"].iter().any(|f| w.starts_with(f)));
    endpoint && method.map_or(fields, |m| m == "POST")
}

/// The release gates of one workflow file: what keeps a tag, a test build, another branch or
/// another person away from the signing secrets, and the release's artifacts from lingering.
pub fn gates(file: &str, text: &str) -> Vec<String> {
    let lines = parse(text);
    let (top, jobs) = split_jobs(&lines);
    let block = on_block(top);
    let started = triggers(block);
    let mut problems = Vec::new();

    for l in push_filters(block) {
        let code = l.code.trim();
        if has_key(code, "tags") || has_key(code, "tags-ignore") {
            problems.push(format!(
                "{file}:{}: a tag starts this workflow: a release starts by hand on main and gets its tag when it is published",
                l.number
            ));
        }
    }
    for (number, event) in &started {
        if event == "push" && !push_has_branches(block) {
            problems.push(format!(
                "{file}:{number}: `push` without `branches:` (or `branches-ignore:`) starts this workflow on every pushed tag too: name the branches"
            ));
        }
        if event == "create" {
            problems.push(format!(
                "{file}:{number}: the `create` event starts this workflow on a new tag: a release gets its tag only when it is published"
            ));
        }
    }

    for (name, job) in &jobs {
        if let Some((number, env)) = environment_name(job)
            && env.contains("${{")
            && env.trim() != SIGNED_ENVIRONMENT
        {
            problems.push(format!(
                "{file}:{number}: job `{name}` names its environment by the expression `{env}`: the only one allowed is `{SIGNED_ENVIRONMENT}`"
            ));
        }
    }

    let entry = started.iter().any(|(_, e)| e != "workflow_call");
    let top_keyed = release_keyed(top);
    let mut any_keyed = false;
    for (name, job) in &jobs {
        let why = top_keyed
            .clone()
            .or_else(|| release_keyed(job))
            .or_else(|| asks_to_sign(job).map(|at| (at, "asks a reusable workflow to sign".to_string())));
        let Some((at, why)) = why else {
            continue;
        };
        any_keyed = true;
        let header = job.first().map_or(at, |l| l.number);

        let job_steps = steps(job);
        if !job_steps.is_empty() {
            let checkouts =
                job_steps.iter().take_while(|s| step_has(s, "uses").is_some_and(|u| u.trim_matches(['"', '\'']).starts_with("actions/checkout@")));
            for step in checkouts {
                for key in ["repository", "ref", "path"] {
                    if step_with(step, key).is_some() {
                        let number = step.first().map_or(header, |l| l.number);
                        problems.push(format!(
                            "{file}:{number}: job `{name}` {why} (line {at}): its checkout before the gate sets `{key}:`, so the gate could come from elsewhere"
                        ));
                    }
                }
            }
            let first = job_steps.iter().find(|s| !step_has(s, "uses").is_some_and(|u| u.trim_matches(['"', '\'']).starts_with("actions/checkout@")));
            match first {
                Some(step) if runs_gate(step) => {
                    let number = step.first().map_or(header, |l| l.number);
                    if step_has(step, "if").is_some() {
                        problems.push(format!("{file}:{number}: job `{name}` {why} (line {at}): its `{GATE}` step has an `if:`; the gate always runs"));
                    }
                    if step_has(step, "continue-on-error").is_some() {
                        problems.push(format!("{file}:{number}: job `{name}` {why} (line {at}): its `{GATE}` step has `continue-on-error`; a refusal stops the job"));
                    }
                    // The gate's shell: its own, else the job's default, else the workflow's.
                    let own = step_has(step, "shell").map(|v| (number, vec![v.trim_matches(['"', '\'']).to_string()], "its own `shell:`"));
                    let default = || {
                        [job_value(job, "defaults"), top_value(top, "defaults")]
                            .into_iter()
                            .flatten()
                            .map(|(n, d)| (n, shells(&d), "`defaults:`"))
                            .find(|(_, s, _)| !s.is_empty())
                    };
                    if let Some((number, shells, from)) = own.or_else(default) {
                        for shell in shells.iter().filter(|s| !GATE_SHELLS.contains(&s.as_str())) {
                            problems.push(format!(
                                "{file}:{number}: job `{name}` {why} (line {at}): its `{GATE}` step runs in `shell: {shell}` ({from}), which may not stop on a refusal: bash or pwsh"
                            ));
                        }
                    }
                }
                _ => problems.push(format!(
                    "{file}:{header}: job `{name}` {why} (line {at}) and doesn't run `{GATE}` first after its checkout: a signing job stops itself unless the run is a release started by hand on main by someone on the allow-list"
                )),
            }
            // SIGN may come from the step, the job or the workflow, in any form: wherever it is
            // set, it is the job's own input, and then the job holds the environment only when it
            // signs. Environment names are compared without regard to case on Windows.
            let signs = env_entries(top)
                .into_iter()
                .chain(env_entries(job))
                .filter(|(_, k, _)| k == "*" || k.eq_ignore_ascii_case("SIGN"))
                .collect::<Vec<_>>();
            for (number, key, sign) in &signs {
                if key == "*" {
                    problems.push(format!(
                        "{file}:{number}: job `{name}` {why} (line {at}): an environment from the expression `{sign}` could set SIGN: name SIGN as `${{{{ inputs.sign }}}}`"
                    ));
                } else if sign != "${{ inputs.sign }}" {
                    problems.push(format!("{file}:{number}: job `{name}` {why} (line {at}): SIGN is `{sign}`, not `${{{{ inputs.sign }}}}`"));
                }
            }
            if !signs.is_empty() {
                let environment = environment_name(job).map(|(_, v)| v.trim().to_string());
                let tied =
                    environment.as_deref() == Some(SIGNED_ENVIRONMENT) || job_value(job, "if").is_some_and(|(_, v)| requires(&v, "inputs.sign"));
                if !tied {
                    problems.push(format!(
                        "{file}:{header}: job `{name}` {why} (line {at}) lets the gate pass an unsigned build (SIGN), so it names its environment only when it signs: `environment: {SIGNED_ENVIRONMENT}` (or `if: inputs.sign`)"
                    ));
                }
            }
            // No step runs after a refused gate with the secrets: no `always()`, `failure()` or
            // `cancelled()` on a step that names a secret or a signing script, nor on any step when
            // the job or the workflow puts a secret in every step's environment.
            let wide = [top_value(top, "env"), job_value(job, "env")]
                .into_iter()
                .flatten()
                .any(|(_, v)| !signing_secrets(&v).iter().all(|s| NOT_RELEASE.contains(&s.as_str())));
            for step in &job_steps {
                let Some(cond) = step_has(step, "if") else {
                    continue;
                };
                if !AFTER_FAILURE.iter().any(|f| cond.contains(f)) {
                    continue;
                }
                let script = step.iter().any(|l| SIGNING_SCRIPTS.iter().any(|sc| l.code.contains(sc)) || l.code.contains(GATE));
                if wide || release_keyed(step).is_some() || script {
                    let number = step.first().map_or(header, |l| l.number);
                    problems.push(format!(
                        "{file}:{number}: job `{name}` {why} (line {at}): a step with `if: {cond}` runs after the gate refused, with a secret or a signing script"
                    ));
                }
            }
        }

        if entry {
            if !needs(job).iter().any(|n| n == "version") {
                problems.push(format!("{file}:{header}: job `{name}` {why} (line {at}) and doesn't need `version`, the job that checks a release run before anything signs"));
            }
            if !job_value(job, "if").is_some_and(|(_, v)| requires(&v, RELEASE_RUN)) {
                problems.push(format!(
                    "{file}:{header}: job `{name}` {why} (line {at}) and doesn't run only on `{RELEASE_RUN}` (one of its `&&` terms, with no `||`)"
                ));
            }
        }
    }

    if entry && any_keyed {
        for (number, event) in &started {
            if event != "workflow_dispatch" {
                problems
                    .push(format!("{file}:{number}: `{event}` starts a workflow that signs: a release starts only by hand (`workflow_dispatch`)"));
            }
        }
        match jobs.iter().find(|(n, _)| *n == "version") {
            None => problems.push(format!("{file}:1: a workflow that signs has no `version` job to check the run first")),
            Some((_, job)) => {
                let header = job.first().map_or(1, |l| l.number);
                let job_steps = steps(job);
                // The gate and the `ci-ok` check run every time: no `if:` may skip either.
                let skippable = |step: &&[Line]| step_has(step, "if").is_some();
                match job_steps.iter().find(|s| runs_gate(s)) {
                    None => problems.push(format!("{file}:{header}: job `version` doesn't run `{GATE}`")),
                    Some(step) if skippable(step) => {
                        problems.push(format!("{file}:{header}: job `version` runs `{GATE}` in a step with an `if:`; it always runs"));
                    }
                    Some(_) => {}
                }
                let ci_step = job_steps.iter().find(|s| {
                    let run = step_run(s).join("\n");
                    run.contains("check_name=ci-ok") && run.contains(".conclusion == \"success\"")
                });
                match ci_step {
                    None => problems.push(format!(
                        "{file}:{header}: job `version` doesn't check that `ci-ok` passed (`.conclusion == \"success\"`) on the commit"
                    )),
                    Some(step) if skippable(step) => {
                        problems.push(format!("{file}:{header}: job `version` checks `ci-ok` in a step with an `if:`; it always runs"));
                    }
                    Some(step) => {
                        let run = step_run(step).join("\n");
                        let number = step.first().map_or(header, |l| l.number);
                        if !ci_ok_only_from_ci(&step_run(step)) {
                            problems.push(format!(
                                "{file}:{number}: job `version` takes a `ci-ok` from any workflow or event: only CI's own (`.github/workflows/ci.yml` on `push` or `merge_group`, compared as a quoted record) counts"
                            ));
                        }
                        if run.contains("||") || run.contains("set +e") {
                            problems.push(format!(
                                "{file}:{number}: job `version`'s `ci-ok` check has `||` or `set +e`, which could let a failed check through"
                            ));
                        }
                    }
                }
                if job.iter().any(|l| l.code.contains("continue-on-error")) {
                    problems.push(format!("{file}:{header}: job `version` has `continue-on-error`: a failed check must stop the run"));
                }
                if !job_steps.last().is_some_and(|s| commands(s).iter().any(|(_, c)| c.contains("release="))) {
                    problems.push(format!("{file}:{header}: job `version` doesn't say `release=` in its last step, after every check"));
                }
            }
        }
    }

    let makes_release = |job: &[Line]| commands(job).into_iter().find(|(_, c)| makes_release(c));
    if jobs.iter().any(|(_, job)| makes_release(job).is_some()) {
        let writes_actions = |ls: &[Line]| ls.iter().find(|l| writes_actions(l.code)).map(|l| l.number);
        if let Some(number) = writes_actions(top) {
            problems
                .push(format!("{file}:{number}: `actions: write` for the whole workflow: only the job that makes the draft deletes the artifacts"));
        }
        for (name, job) in &jobs {
            let header = job.first().map_or(1, |l| l.number);
            match makes_release(job) {
                Some((create, _)) => {
                    if writes_actions(job).is_none() {
                        problems
                            .push(format!("{file}:{header}: job `{name}` makes a release without `actions: write` to delete the run's artifacts"));
                    }
                    let deletes = steps(job).iter().any(|step| {
                        step.first().is_some_and(|l| l.number > create)
                            && step_has(step, "if").is_none_or(|c| {
                                // `success()` is what GitHub applies when there is no `if:`.
                                let c = c.trim_matches(['"', '\'']).trim();
                                let c = c.strip_prefix("${{").and_then(|c| c.strip_suffix("}}")).unwrap_or(c).trim();
                                c == "success()"
                            })
                            && step_run(step).iter().any(|c| c.contains("/artifacts/") && c.contains("DELETE"))
                    });
                    if !deletes {
                        problems.push(format!(
                            "{file}:{header}: job `{name}` makes a release and doesn't delete the run's artifacts in a later step that always runs"
                        ));
                    }
                }
                None => {
                    if let Some(number) = writes_actions(job) {
                        problems.push(format!("{file}:{number}: job `{name}` has `actions: write`: only the job that makes the draft does"));
                    }
                }
            }
        }
    }
    problems
}

/// The `"<workflow path> <event>"` records whose `ci-ok` a release takes: CI's own workflow, on a
/// push to main or in the merge queue (which run the whole suite), not a pull request's run.
const CI_RECORDS: &[&str] = &[".github/workflows/ci.yml push", ".github/workflows/ci.yml merge_group"];

/// Whether a quoted word is one of [`CI_RECORDS`].
fn is_ci_record(word: &str) -> bool {
    let word = word.trim();
    ['"', '\''].iter().any(|q| word.strip_prefix(*q).and_then(|w| w.strip_suffix(*q)).is_some_and(|w| CI_RECORDS.contains(&w)))
}

/// Whether these commands take a `ci-ok` only from a record of [`CI_RECORDS`]: every workflow
/// path outside a message (`echo`, `printf`, `:`) is the start of a quoted record; and a `test`,
/// `[` or `[[` compares with one, or a `case` has a pattern of records alone and a `*)` that
/// skips or stops. A path named only in a message, a path without its event, another event or
/// another workflow decides nothing and is refused.
fn ci_ok_only_from_ci(commands: &[String]) -> bool {
    const PATH: &str = ".github/workflows/";
    let decides = |c: &&String| !matches!(c.split_whitespace().next().unwrap_or_default(), "echo" | "printf" | ":");
    let code: Vec<&String> = commands.iter().filter(decides).collect();
    // Each path is quoted, and the quoted word is a whole record.
    let quoted_records = code.iter().all(|c| {
        c.match_indices(PATH).all(|(i, _)| {
            let quote = i.checked_sub(1).and_then(|q| c.get(q..i)).and_then(|q| q.chars().next());
            let Some(quote) = quote.filter(|q| matches!(q, '"' | '\'')) else {
                return false;
            };
            let rest = c.get(i..).unwrap_or_default();
            rest.find(quote).and_then(|end| rest.get(..end)).is_some_and(|w| CI_RECORDS.contains(&w))
        })
    });
    let names = |c: &&&String| c.contains(PATH);
    let test = code.iter().filter(names).any(|c| {
        let c = format!(" {c} ");
        [" test ", " [ ", " [[ "].iter().any(|t| c.contains(t)) && [" = ", " == ", " != "].iter().any(|op| c.contains(op))
    });
    // `".github/workflows/ci.yml push" | ".github/workflows/ci.yml merge_group") ;;`, then `*) continue ;;`.
    let pattern = code.iter().filter(names).any(|c| {
        let c = c.trim_end_matches(";;").trim_end();
        c.strip_suffix(')').is_some_and(|alts| alts.split('|').all(is_ci_record))
    });
    let other = code.iter().any(|c| c.starts_with("*)") && (has_word(c, "continue") || has_word(c, "exit")));
    quoted_records && (test || (pattern && other))
}

/// What in a script Bash 3.2 (the macOS runner's `bash`) can't run: case changes (`${a,,}`,
/// `${a^^}`), `${a@Q}`, associative arrays and namerefs, `mapfile`/`readarray`, `coproc`, `|&`
/// and `;&`/`;;&`.
pub fn bash3(file: &str, text: &str) -> Vec<String> {
    const WORDS: &[&str] = &["declare -A", "local -A", "typeset -A", "declare -n", "local -n", "mapfile", "readarray", "coproc", "|&", ";&"];
    let mut problems = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let code = strip_comment(raw);
        let word = WORDS.iter().find(|w| code.contains(*w)).copied();
        // `${name` or `${name[…]` then `,` `^` or `@x}`.
        let expansion = code.match_indices("${").any(|(at, _)| {
            let rest = code.get(at + 2..).unwrap_or_default();
            let name = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let mut after = rest.get(name..).unwrap_or_default();
            if name > 0 && after.starts_with('[') {
                after = after.find(']').and_then(|e| after.get(e + 1..)).unwrap_or_default();
            }
            name > 0 && (after.starts_with([',', '^']) || (after.starts_with('@') && after.get(2..3) == Some("}")))
        });
        if let Some(found) = word.or(expansion.then_some("a case change or `@` operator in `${…}`")) {
            problems.push(format!("{file}:{}: `{found}` needs Bash 4, and the macOS runner's bash is 3.2", i + 1));
        }
    }
    problems
}

/// The workflows on the way to a release: each started workflow with a job that signs, and every
/// workflow of this repository they call, and those call, in turn.
fn release_path(texts: &[(String, String)]) -> Vec<String> {
    let mut path: Vec<String> = texts
        .iter()
        .filter(|(_, text)| {
            let lines = parse(text);
            let (top, jobs) = split_jobs(&lines);
            let entry = triggers(on_block(top)).iter().any(|(_, e)| e != "workflow_call");
            entry && (release_keyed(top).is_some() || jobs.iter().any(|(_, j)| release_keyed(j).is_some() || asks_to_sign(j).is_some()))
        })
        .map(|(n, _)| n.clone())
        .collect();
    let mut at = 0;
    while let Some(name) = path.get(at).cloned() {
        at += 1;
        let Some((_, text)) = texts.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        for l in parse(text) {
            let code = l.code.trim();
            let code = code.strip_prefix("- ").unwrap_or(code);
            let used = code.strip_prefix("uses:").map(|u| u.trim().trim_matches(['"', '\'']));
            if let Some(called) = used.and_then(|u| u.strip_prefix("./.github/workflows/").or_else(|| u.strip_prefix("$/.github/workflows/"))) {
                let called = called.trim().to_string();
                if !path.contains(&called) {
                    path.push(called);
                }
            }
        }
    }
    path
}

/// In a workflow on the way to a release, every uploaded artifact is kept [`RETENTION`] days (or
/// one).
pub fn retention(file: &str, text: &str) -> Vec<String> {
    let lines = parse(text);
    let (_, jobs) = split_jobs(&lines);
    let mut problems = Vec::new();
    for (name, job) in &jobs {
        for step in steps(job) {
            // `actions/upload-artifact/merge@…` too; owner and name in any case, as GitHub reads them.
            let uses = step_has(step, "uses").map(|u| u.trim_matches(['"', '\'']).to_ascii_lowercase()).unwrap_or_default();
            if !uses.starts_with("actions/upload-artifact@") && !uses.starts_with("actions/upload-artifact/merge@") {
                continue;
            }
            let number = step.first().map_or(1, |l| l.number);
            let days = step_with(step, "retention-days");
            let days = days.as_deref().map(|d| if d.starts_with("${{") { d } else { d.trim_matches(['"', '\'']) });
            if !matches!(days, Some(d) if d == "1" || d == RETENTION) {
                problems.push(format!(
                    "{file}:{number}: job `{name}` uploads an artifact kept {}: on the way to a release it is `retention-days: {RETENTION}`",
                    days.map_or("the default 90 days".to_string(), |d| format!("`{d}` days"))
                ));
            }
        }
    }
    problems
}

#[cfg(test)]
#[path = "workflows_tests.rs"]
mod workflows_tests;

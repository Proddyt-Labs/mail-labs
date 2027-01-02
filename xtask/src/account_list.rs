// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo xtask account-list`: which accounts there are, in what order, which one is the default
//! and what each can do is answered in one place, `crates/model/src/accounts.rs` (#775). Code
//! outside `crates/model` asks there and doesn't go through `Mailbox::accounts` itself.
//!
//! The files that did when the check came in are listed in `xtask/account-list-readers.txt`, each
//! with how many times. A file that does it more often than listed fails, and so does one that
//! does it less (lower its count, or take it off), so the list shrinks. A count goes up only for
//! code moved from another file, and for what no call there does: changing every account at once,
//! as an undo does (`for a in &mut out.accounts`). Tests (a file brought in with `#[cfg(test)] mod name;` too) and
//! examples may read the accounts as they like.
//!
//! Every `.accounts` field counts, read or changed, whatever the mailbox is called there (`mb`,
//! `now`, `self.mailbox`) and with any line breaks around the dot; a call (`.accounts()`), a
//! comment and a string don't. Other types have a field of that name too:
//! [`NOT_THE_MAILBOX`] says which are left out.
//!
//! What it can't see: this reads text, not types. A mailbox taken apart (`Mailbox { accounts, .. }`)
//! or a macro that builds the access passes unseen, and so does a file that drops one read and adds
//! another. Review keeps those out, and a count that went up.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use crate::text_part::parse_list;
use crate::wasm_clock::code_only;

pub const LIST: &str = "xtask/account-list-readers.txt";

/// What has an `accounts` of its own, by the name right before the dot: the file (empty: any
/// file) and the name.
const NOT_THE_MAILBOX: &[(&str, &str)] = &[
    // The mailbox's own methods are in `crates/model`; elsewhere `self` is another type.
    ("", "self"),
    // `Session::sync_progress`: the accounts of a Send/Receive under way.
    ("", "sync_progress"),
    // The senders' facts the warnings were last worked out from.
    ("crates/engine/src/sender_warnings.rs", "known"),
    // Who waits for a pull to refresh, and for which accounts.
    ("crates/mobile/src/sync.rs", "w"),
    // A summary of calendars: the accounts they are of.
    ("crates/engine/src/cmd/calendar/share.rs", "summary"),
];

const MARK: &str = "#[cfg(test)]";

/// Whether the check reads this Rust file: not the model, a test, an example or this tool.
pub fn is_checked(path: &str) -> bool {
    !(crate::test_files::is_test_file(path) || path.contains("/examples/") || path.starts_with("crates/model/") || path.starts_with("xtask/"))
}

/// The lines (from 1) of `text`, the file at `path`, that go through the mailbox's `accounts`: a
/// line is there once for each time.
pub fn reads(path: &str, text: &str) -> Vec<usize> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let code = without_inline_tests(&code_only(text));
    code.match_indices("accounts")
        .filter(|(at, name)| {
            let before = code.get(..*at).unwrap_or_default().trim_end();
            let after = code.get(at + name.len()..).unwrap_or_default();
            let Some(owner) = before.strip_suffix('.').filter(|b| !b.ends_with('.')) else { return false };
            if after.starts_with(ident) || after.trim_start().starts_with('(') {
                return false;
            }
            let owner = owner.trim_end();
            let owner = owner.get(owner.trim_end_matches(ident).len()..).unwrap_or_default();
            !NOT_THE_MAILBOX.iter().any(|(file, other)| *other == owner && (file.is_empty() || *file == path))
        })
        .map(|(at, _)| code.get(..at).unwrap_or_default().matches('\n').count() + 1)
        .collect()
}

/// The item `marked` begins with: what follows a `#[cfg(test)]`, past any other attributes and
/// `pub` or `pub(…)`.
fn item(marked: &str) -> &str {
    let mut item = marked.trim_start();
    while let Some((_, after)) = item.strip_prefix("#[").and_then(|a| a.split_once(']')) {
        item = after.trim_start();
    }
    let Some(public) = item.strip_prefix("pub") else { return item };
    let public = public.strip_prefix('(').and_then(|p| p.split_once(')')).map_or(public, |(_, after)| after);
    public.strip_prefix(char::is_whitespace).map_or(item, str::trim_start)
}

/// The files the `#[cfg(test)] mod name;`s of `text`, the file at `path`, may be in: tests under
/// any name (`apps/mailcraft/src/favorites_flow.rs`). A `#[path]` isn't followed:
/// such a file is a `_tests.rs` one, or is checked.
pub fn test_modules(path: &str, text: &str) -> Vec<String> {
    let folder = match path.rsplit_once('/') {
        Some((folder, "main.rs" | "lib.rs" | "mod.rs")) => folder,
        _ => path.strip_suffix(".rs").unwrap_or(path),
    };
    code_only(text)
        .split(MARK)
        .skip(1)
        .filter_map(|marked| item(marked).strip_prefix("mod ")?.split_once(';'))
        .map(|(name, _)| name.trim())
        .filter(|name| name.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .flat_map(|name| [format!("{folder}/{name}.rs"), format!("{folder}/{name}/mod.rs")])
        .collect()
}

/// `code` ([`code_only`]) with what is inside each `#[cfg(test)] mod … { … }` turned to spaces,
/// line breaks kept.
fn without_inline_tests(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(at) = rest.find(MARK) {
        let (before, marked) = rest.split_at(at + MARK.len());
        out.push_str(before);
        rest = marked;
        let Some(open) = marked.find('{').filter(|_| item(marked).starts_with("mod ")) else { continue };
        // (`mod tests;` is a file of its own.)
        if marked.get(..open).is_some_and(|m| m.contains(';')) {
            continue;
        }
        let mut depth = 0usize;
        let end = marked
            .char_indices()
            .skip_while(|(i, _)| *i < open)
            .find(|(_, c)| {
                match c {
                    '{' => depth += 1,
                    '}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                depth == 0
            })
            .map_or(marked.len(), |(i, _)| i);
        let (inside, after) = marked.split_at(end);
        out.extend(inside.chars().map(|c| if c == '\n' { c } else { ' ' }));
        rest = after;
    }
    out.push_str(rest);
    out
}

/// What is wrong, given each file's reads (`found`, files with none left out) and the list: the
/// files that read it more than listed, and the lines of the list to lower or take off.
pub fn problems(found: &[(String, Vec<usize>)], listed: &[(&str, usize)]) -> (Vec<String>, Vec<String>) {
    let (mut more, mut fewer) = (Vec::new(), Vec::new());
    for (path, lines) in found {
        let n = lines.len();
        let allowed = listed.iter().find(|(p, _)| p == path).map_or(0, |(_, allowed)| *allowed);
        if n > allowed {
            let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
            more.push(format!("{path}: {n}, {allowed} listed (line {})", lines.join(", ")));
        } else if n < allowed {
            fewer.push(format!("{path}: {n}, {allowed} listed"));
        }
    }
    for (path, _) in listed {
        if !found.iter().any(|(p, _)| p == path) {
            fewer.push(format!("{path}: take the line off"));
        }
    }
    (more, fewer)
}

/// The text of the file at `path`, `None` when it is gone (deleted, and git not told yet). One that
/// is there and can't be read is an error: its reads would pass unseen.
pub fn text_of(root: &Path, path: &str) -> Result<Option<String>, String> {
    match std::fs::read_to_string(root.join(path)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{path}: {e}")),
    }
}

pub fn run(root: &Path) -> Result<(), String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard", "*.rs"])
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-files: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    // (`-z`: names as they are; without it git quotes one with other letters than A to Z.)
    let mut files: Vec<(String, String)> = Vec::new();
    for path in String::from_utf8_lossy(&out.stdout).split('\0').filter(|f| !f.is_empty() && is_checked(f)) {
        if let Some(text) = text_of(root, path)? {
            files.push((path.to_owned(), text));
        }
    }
    let tests: HashSet<String> = files.iter().flat_map(|(f, text)| test_modules(f, text)).collect();
    let found: Vec<(String, Vec<usize>)> = files
        .iter()
        .filter(|(f, _)| !tests.contains(f))
        .map(|(f, text)| (f.clone(), reads(f, text)))
        .filter(|(_, lines)| !lines.is_empty())
        .collect();
    let list = std::fs::read_to_string(root.join(LIST)).map_err(|e| format!("{LIST}: {e}"))?;
    let (more, fewer) = problems(&found, &parse_list(LIST, &list)?);
    let mut errors = Vec::new();
    if !more.is_empty() {
        errors.push(format!(
            "new code goes through `mailbox.accounts` itself. Ask crates/model/src/accounts.rs instead (#775):\n  \
             - those the folder pane lists, in its order (no online archive): `Mailbox::account_rows()`\n  \
             - one by its id: `Mailbox::account_row(id)`; to change it, `Mailbox::account_mut(id)`\n  \
             - the default one: `Mailbox::default_account_row()`\n  \
             - one that can do something: `Mailbox::suitable_account(preferred, AccountRow::can_…)`\n  \
             - what an account can do: the `can_…` checks of `AccountRow`\n  \
             - whose an address is: `Mailbox::is_owners(email)`, `Mailbox::account_row_with_own_address(email)`\n\
             Something about the accounts that isn't there yet is added there.\n\
             Raising a count in {LIST} is fine for two things:\n  \
             - code moved from another file, which takes its count along\n  \
             - code that changes every account at once, as an undo does (`for a in &mut out.accounts`): \
             no call above does that. Say so in the pull request\n\
             Code that repairs a mailbox goes into `Mailbox::repair` in crates/model, which this doesn't check.\n\
             An `accounts` that isn't the mailbox's goes into NOT_THE_MAILBOX in xtask/src/account_list.rs.\n\
             Where:\n  {}",
            more.join("\n  ")
        ));
    }
    if !fewer.is_empty() {
        errors.push(format!("fewer places go through `mailbox.accounts` than {LIST} says; bring it down:\n  {}", fewer.join("\n  ")));
    }
    if errors.is_empty() {
        let places: usize = found.iter().map(|(_, lines)| lines.len()).sum();
        println!("account-list: no new reads of `mailbox.accounts` ({places} older ones in {} files still to move)", found.len());
        return Ok(());
    }
    Err(errors.join("\n"))
}

#[cfg(test)]
#[path = "account_list_tests.rs"]
mod tests;

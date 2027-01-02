// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `cargo xtask spdx [--fix]`: every Rust and Kotlin (`.kt`, `.kts`) source file and every
//! script (`.sh`, `.py`, `.ps1`) starts with its copyright and licence (REUSE-style SPDX lines; in
//! a script after its `#!` line), so a file copied out of the repository still says whose it is and
//! under what terms (Kotlin only under `apps/mailcraft-android`). `--fix` adds the lines to the
//! files that lack them.

use std::path::Path;
use std::process::Command;

pub const HEADER: &str = "// SPDX-FileCopyrightText: MailCraft contributors\n// SPDX-License-Identifier: MIT OR Apache-2.0\n";

/// The endings of the files that carry the lines, as git takes them.
const SOURCES: [&str; 6] = ["*.rs", "*.kt", "*.kts", "*.sh", "*.py", "*.ps1"];

fn is_script(file: &str) -> bool {
    [".sh", ".py", ".ps1"].iter().any(|ext| file.ends_with(ext))
}

/// [`HEADER`] as `file` writes a comment: `#` in a script, `//` in the rest.
fn header(file: &str) -> String {
    if is_script(file) { HEADER.replace("// ", "# ") } else { HEADER.to_owned() }
}

/// A script's `text` cut after its `#!` line, which has to stay the first (empty when it has none;
/// in Rust, `#!` starts an attribute).
fn split_shebang<'a>(file: &str, text: &'a str) -> (&'a str, &'a str) {
    let end = if is_script(file) && text.starts_with("#!") { text.find('\n').map_or(text.len(), |at| at + 1) } else { 0 };
    text.split_at_checked(end).unwrap_or(("", text))
}

/// Whether `text` starts with the lines of [`header`], whatever its line endings (a Windows
/// checkout has CRLF).
fn has_header(file: &str, text: &str) -> bool {
    let mut lines = split_shebang(file, text).1.lines();
    header(file).lines().all(|want| lines.next() == Some(want))
}

/// `text` with the lines of [`header`] put in.
fn with_header(file: &str, text: &str) -> String {
    let (shebang, rest) = split_shebang(file, text);
    let end = if shebang.is_empty() || shebang.ends_with('\n') { "" } else { "\n" };
    format!("{shebang}{end}{}{rest}", header(file))
}

/// The source files and scripts among `files` whose text doesn't start with [`header`].
pub fn missing(files: &[String], read: impl Fn(&str) -> Option<String>) -> Vec<&str> {
    files.iter().filter(|f| is_source(f)).filter(|f| read(f).is_some_and(|text| !has_header(f, &text))).map(String::as_str).collect()
}

fn is_source(file: &str) -> bool {
    SOURCES.iter().any(|glob| file.ends_with(glob.trim_start_matches('*')))
}

pub fn run(root: &Path, fix: bool) -> Result<(), String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .args(SOURCES)
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    let files: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect();
    let read = |f: &str| std::fs::read_to_string(root.join(f)).ok();
    let miss = missing(&files, read);
    if miss.is_empty() {
        println!("spdx: all {} source files carry their copyright and licence", files.len());
        return Ok(());
    }
    if !fix {
        return Err(format!("{} source file(s) lack the SPDX lines (run `cargo xtask spdx --fix`):\n  {}", miss.len(), miss.join("\n  ")));
    }
    for f in &miss {
        let path = root.join(f);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{f}: {e}"))?;
        std::fs::write(&path, with_header(f, &text)).map_err(|e| format!("{f}: {e}"))?;
    }
    println!("spdx: added the lines to {} file(s)", miss.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_rust_files_without_the_lines() {
        let files = vec!["a.rs".to_string(), "b.rs".into(), "c.md".into(), "gone.rs".into(), "crlf.rs".into()];
        let read = |f: &str| match f {
            "a.rs" => Some(format!("{HEADER}fn a() {{}}\n")),
            "b.rs" => Some("//! b\n".into()),
            "crlf.rs" => Some(HEADER.replace('\n', "\r\n")),
            "c.md" => Some("# c\n".into()),
            _ => None,
        };
        assert_eq!(missing(&files, read), vec!["b.rs"]);
    }

    #[test]
    fn finds_kotlin_files_without_the_lines() {
        let files = vec!["A.kt".to_string(), "B.kt".into(), "build.gradle.kts".into()];
        let read = |f: &str| match f {
            "A.kt" => Some(format!("{HEADER}package x\n")),
            _ => Some("package x\n".into()),
        };
        assert_eq!(missing(&files, read), vec!["B.kt", "build.gradle.kts"]);
    }

    #[test]
    fn a_script_carries_the_lines_after_its_first() {
        let files = vec!["a.sh".to_string(), "b.py".into(), "c.ps1".into(), "d.sh".into()];
        let read = |f: &str| match f {
            "a.sh" => {
                Some("#!/bin/sh\n# SPDX-FileCopyrightText: MailCraft contributors\n# SPDX-License-Identifier: MIT OR Apache-2.0\ntrue\n".into())
            }
            "b.py" => Some("#!/usr/bin/env python3\nprint()\n".into()),
            // The `//` form is no comment in a script.
            "d.sh" => Some(format!("#!/bin/sh\n{HEADER}")),
            _ => Some("exit 0\n".into()),
        };
        assert_eq!(missing(&files, read), vec!["b.py", "c.ps1", "d.sh"]);
        for (file, first) in [("b.py", "#!/usr/bin/env python3\n"), ("c.ps1", "# SPDX-FileCopyrightText"), ("x.rs", "// SPDX-FileCopyrightText")] {
            let text = with_header(file, &read(file).unwrap());
            assert!(text.starts_with(first) && has_header(file, &text), "{file}: {text}");
        }
    }

    #[test]
    fn a_first_line_out_of_the_ordinary_stays_first() {
        for (file, text, first) in [
            ("a.sh", "#! /bin/sh\ntrue\n", "#! /bin/sh"),
            ("b.sh", "#!/bin/sh", "#!/bin/sh"),
            ("c.rs", "#![allow(dead_code)]\n", "// SPDX-FileCopyrightText: MailCraft contributors"),
        ] {
            let fixed = with_header(file, text);
            assert_eq!(fixed.lines().next(), Some(first), "{file}");
            assert!(has_header(file, &fixed), "{file}: {fixed}");
        }
    }
}

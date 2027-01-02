// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

fn found(text: &str) -> Vec<(usize, &'static str)> {
    scan(text).calls
}

#[test]
fn every_way_to_name_the_temporary_folder_is_found() {
    for (text, what) in [
        ("fn f() { let p = std::env::temp_dir().join(\"x\"); }", "temp_dir"),
        ("use std::env::temp_dir;", "temp_dir"),
        ("use std::env::temp_dir as place;", "temp_dir"),
        ("fn f() { g(env :: temp_dir) }", "temp_dir"),
        ("fn f() { std::env::r#temp_dir(); }", "temp_dir"),
        ("use tempfile::Builder;", "tempfile"),
        ("fn f() { let d = tempfile::tempdir(); }", "tempfile"),
        ("extern crate tempfile as t;", "tempfile"),
        ("fn f() { std::env::var_os(\"TMPDIR\"); }", "\"TMPDIR\""),
        ("fn f() { std::fs::write(\"/tmp/shot.png\", b); }", "\"/tmp"),
        ("const P: &str = r\"/var/tmp\";", "\"/var/tmp"),
        ("fn f() { File::create(\"/dev/shm/x\"); }", "\"/dev/shm"),
    ] {
        assert_eq!(found(text), vec![(1, what)], "{text}");
    }
}

#[test]
fn comments_other_names_and_other_strings_are_no_use_of_it() {
    let text =
        "// std::env::temp_dir()\n/* tempfile */\nfn my_temp_dir() { let temp_dirs = \"temp_dir\"; f(\"/tmpfs\", \"see /tmp/x\", \"TEMPO\"); }\n";
    assert_eq!(found(text), vec![]);
}

/// Clippy on one system sees none of these but its own: here each is read, whatever it is for.
#[test]
fn code_for_any_system_or_feature_is_read_and_only_tests_are_not() {
    for cfg in
        ["windows", "target_os = \"macos\"", "not(test)", "any(test, windows)", "feature = \"extra\"", "target_arch = \"wasm32\"", "debug_assertions"]
    {
        let text = format!("#[cfg({cfg})]\nfn f() {{ std::env::temp_dir(); }}\n");
        assert_eq!(found(&text), vec![(2, "temp_dir")], "{cfg}");
    }
    for cfg in ["test", "all(test, unix)", "all(unix, any(test))"] {
        let text = format!("#[cfg({cfg})]\nmod t {{ fn f() {{ std::env::temp_dir(); }} }}\nfn g() {{ temp_dir(); }}\n");
        assert_eq!(found(&text), vec![(3, "temp_dir")], "{cfg}");
    }
}

#[test]
fn a_file_is_a_test_only_when_tests_alone_declare_it() {
    let root = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let file = root.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    const USE: &str = "fn f() { std::env::temp_dir(); }\n";
    write("a/Cargo.toml", "");
    write("a/build.rs", USE);
    write(
        "a/src/lib.rs",
        "mod plain;\n#[cfg(test)]\nmod flow;\n#[cfg(windows)]\nmod for_windows;\nmod named_tests;\n#[cfg(test)]\n#[path = \"x_tests.rs\"]\nmod tests;\n",
    );
    write("a/src/plain.rs", USE);
    write("a/src/for_windows.rs", USE);
    // Named like a test, and compiled into the program.
    write("a/src/named_tests.rs", USE);
    // Tests, one of them not named like one, and what only they declare.
    write("a/src/flow.rs", &format!("mod deeper;\n{USE}"));
    write("a/src/flow/deeper.rs", USE);
    write("a/src/x_tests.rs", USE);
    write("a/tests/window.rs", USE);
    // Declared by nothing that is read (`include!`, or forgotten).
    write("a/src/loose_tests.rs", USE);
    write("a/examples/shot.rs", USE);
    let files: Vec<PathBuf> = [
        "a/build.rs",
        "a/src/lib.rs",
        "a/src/plain.rs",
        "a/src/for_windows.rs",
        "a/src/named_tests.rs",
        "a/src/flow.rs",
        "a/src/flow/deeper.rs",
        "a/src/x_tests.rs",
        "a/tests/window.rs",
        "a/src/loose_tests.rs",
        "a/examples/shot.rs",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    let found: Vec<String> = uses(root.path(), &files).unwrap().keys().map(|p| p.display().to_string()).collect();
    let want = ["a/build.rs", "a/examples/shot.rs", "a/src/for_windows.rs", "a/src/loose_tests.rs", "a/src/named_tests.rs", "a/src/plain.rs"];
    assert_eq!(found, want);
}

#[test]
fn a_use_that_is_not_listed_fails_and_so_does_one_that_is_gone() {
    let listed = parse_list("# why this list\n\na.rs 2  # the folder itself\ngone.rs 1  # moved\n").unwrap();
    let found = BTreeMap::from([
        (PathBuf::from("a.rs"), vec![(1, "temp_dir"), (2, "temp_dir"), (9, "temp_dir")]),
        (PathBuf::from("new.rs"), vec![(4, "tempfile")]),
    ]);
    let problems = problems(&found, &listed);
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert!(problems[0].starts_with("a.rs: 3 use(s), 2 listed"));
    assert!(problems[1].starts_with("new.rs: 1 use(s), 0 listed: tempfile at line 4"));
    assert!(problems[2].starts_with("gone.rs: no longer uses it"));
}

#[test]
fn a_listed_file_says_how_often_and_why() {
    for wrong in ["a.rs 1", "a.rs 1  #  ", "a.rs  # why", "a.rs one  # why", "a.rs 1  # why\na.rs 2  # again"] {
        assert!(parse_list(wrong).is_err(), "{wrong}");
    }
}

/// Every use in the repository, as it is now, is one the list gives a reason for.
#[test]
fn this_repository_uses_it_only_where_listed() {
    run(&crate::root()).unwrap();
}

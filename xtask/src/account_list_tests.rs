// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::path::Path;

use super::{is_checked, problems, reads, test_modules, text_of};

const FILE: &str = "crates/engine/src/list.rs";

#[test]
fn the_mailbox_s_accounts_count_whatever_it_is_called() {
    for code in [
        "s.mailbox.accounts.iter()",
        "for a in &mut mb.accounts {}",
        "let same = now.accounts == to_be;",
        "self.mailbox.accounts.len()",
        "app.mailbox().accounts.first()",
        "s.mailbox\n    .accounts\n    .iter()",
        "s.mailbox. // why\n    accounts.iter()",
        "mb.accounts = Vec::new();",
        "f(&mb.accounts)",
    ] {
        assert_eq!(reads(FILE, code).len(), 1, "{code}");
    }
    assert_eq!(reads(FILE, "now.accounts.iter().chain(&to.accounts)"), [1, 1]);
    assert_eq!(reads(FILE, "let a = 1;\nlet n = mb.accounts.len();\n\nmb\n    .accounts\n"), [2, 5]);
}

#[test]
fn other_names_calls_comments_and_strings_do_not_count() {
    for code in [
        "mailbox.accounts_in_order()",
        "mailbox.account_rows()",
        "session.accounts()",
        "session.accounts ()",
        "s.primary_accounts.get(c)",
        "let accounts = 1;",
        "for a in 0..accounts {}",
        "// mb.accounts",
        "/* mb.accounts */",
        "/// [`Mailbox`]: `mb.accounts`\nfn f() {}",
        "let s = \"mb.accounts\";",
        "let s = r#\"mb.accounts\"#;",
        "self.accounts.get(&id)",
        "s.sync_progress.accounts.iter()",
        "s.sync_progress\n    .accounts\n    .iter()",
    ] {
        assert!(reads(FILE, code).is_empty(), "{code}");
    }
}

#[test]
fn a_name_left_out_in_one_file_counts_in_another() {
    assert!(reads("crates/mobile/src/sync.rs", "w.accounts.len()").is_empty());
    assert_eq!(reads(FILE, "w.accounts.len()"), [1]);
    assert_eq!(reads(FILE, "myself.accounts.len()"), [1]);
}

#[test]
fn an_inline_test_module_does_not_count_and_what_follows_it_does() {
    let code = "#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    fn f() { mb.accounts.len(); }\n}\nfn g() { mb.accounts.len(); }\n";
    assert_eq!(reads(FILE, code), [6]);
    assert_eq!(reads(FILE, "#[cfg(test)]\nmod tests;\nfn g() { mb.accounts.len(); }"), [3]);
    assert_eq!(reads(FILE, "#[cfg(test)]\nuse a::b;\nfn g() { mb.accounts.len(); }"), [3]);
    for module in ["pub mod testing", "pub(crate) mod testing", "pub(super) mod testing", "pub(in crate::a) mod testing"] {
        let code = format!("#[cfg(test)]\n{module} {{\n    fn f() {{ mb.accounts.len(); }}\n}}\nfn g() {{ mb.accounts.len(); }}\n");
        assert_eq!(reads(FILE, &code), [5], "{module}");
    }
    // Never closed: nothing after it, and no panic.
    assert!(reads(FILE, "#[cfg(test)]\nmod tests { mb.accounts").is_empty());
}

#[test]
fn a_file_brought_in_for_tests_only_is_a_test_whatever_its_name() {
    let code = "mod a;\n#[cfg(test)]\nmod mail_flow;\n#[cfg(test)]\n#[allow(dead_code)]\npub mod ports;\n#[cfg(test)]\nmod tests { mod x; }\nmod b;";
    let app = ["src/mail_flow.rs", "src/mail_flow/mod.rs", "src/ports.rs", "src/ports/mod.rs"];
    assert_eq!(test_modules("src/main.rs", code), app);
    assert_eq!(test_modules("src/mail.rs", "#[cfg(test)]\nmod flow;"), ["src/mail/flow.rs", "src/mail/flow/mod.rs"]);
    assert_eq!(test_modules("src/mail.rs", "#[cfg(test)]\npub(crate) mod flow;"), ["src/mail/flow.rs", "src/mail/flow/mod.rs"]);
    assert!(test_modules("src/main.rs", "mod a;\n// #[cfg(test)]\nmod b;").is_empty());
}

#[test]
fn the_model_tests_and_examples_are_left_out() {
    for path in [
        "crates/model/src/mailbox.rs",
        "crates/engine/src/tests.rs",
        "crates/engine/src/list_tests.rs",
        "crates/engine/tests/a.rs",
        "crates/engine/examples/mailbox_bench.rs",
        "xtask/src/account_list.rs",
    ] {
        assert!(!is_checked(path), "{path}");
    }
    assert!(is_checked(FILE));
    assert!(is_checked("crates/mime-model/src/lib.rs"));
}

#[test]
fn the_list_is_what_the_code_does() {
    let listed = [("a.rs", 2), ("b.rs", 1)];
    assert_eq!(problems(&[("a.rs".into(), vec![1, 2]), ("b.rs".into(), vec![7])], &listed), (vec![], vec![]));
    // One more in a listed file, and a new file.
    let (more, fewer) = problems(&[("a.rs".into(), vec![1, 2, 9]), ("b.rs".into(), vec![7]), ("c.rs".into(), vec![4])], &listed);
    assert_eq!(more, ["a.rs: 3, 2 listed (line 1, 2, 9)", "c.rs: 1, 0 listed (line 4)"]);
    assert!(fewer.is_empty());
    // One fewer, and a file with none left.
    let (more, fewer) = problems(&[("a.rs".into(), vec![1])], &listed);
    assert!(more.is_empty());
    assert_eq!(fewer, ["a.rs: 1, 2 listed", "b.rs: take the line off"]);
}

#[test]
fn a_file_that_cannot_be_read_is_an_error_and_a_deleted_one_is_not() {
    let xtask = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(text_of(xtask, "src/main.rs").unwrap().is_some());
    assert_eq!(text_of(xtask, "src/deleted.rs"), Ok(None));
    // (A folder can't be read as a file.)
    assert!(text_of(xtask, "src").unwrap_err().starts_with("src: "));
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Documents kept beside the mailbox that the computer refused to remove (#2816): said in the
//! Send/Receive problems, once, at most 32 named and the rest counted, and cleared when another
//! mailbox is opened. Unix only: the refusals are made with permissions.
#![cfg(unix)]

use mailcraft_engine::Session;
use serde_json::json;

use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("mc-ui-dav-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(entries) = std::fs::read_dir(self.0.join("mailbox.mailcraft.dav")) {
            for e in entries.flatten() {
                let _ = std::fs::set_permissions(e.path(), std::fs::Permissions::from_mode(0o755));
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn app(scratch: &Scratch) -> MailApp {
    let mut a =
        MailApp::new(Session::at(mailcraft_model::Mailbox::with_local_account("Noor Haddad", "noor@example.org"), NOW, 0), Services::default());
    a.autosave = false;
    a.session.path = Some(scratch.0.join("mailbox.mailcraft"));
    a
}

#[test]
fn a_refusal_found_after_the_command_is_shown_once_in_the_send_receive_problems_and_no_box_opens() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("shown");
    let mut a = app(&scratch);
    let file = a.session.path.clone().unwrap();
    let stuck = mailcraft_engine::store::dav_dir(&file).join("5.gone-1-2-3");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("doc"), "d").unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::File::create(stuck.join("probe")).is_ok() {
        eprintln!("SKIPPED: permissions don't bind this user (the superuser)");
        return;
    }
    assert!(!a.has_sync_problems());
    mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&file));
    mailcraft_engine::dav_raw::settle();
    a.note_refused_documents();
    assert!(a.has_sync_problems(), "the status bar's red link is there");
    let lines = a.sync_problem_lines();
    assert!(lines.iter().any(|l| l.contains(&stuck.display().to_string())), "with where they are: {lines:?}");
    assert!(a.dialog.is_none() && a.refused.is_none(), "nothing modal for what was found in the background");
    let shown = lines.len();
    mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&file));
    mailcraft_engine::dav_raw::settle();
    a.note_refused_documents();
    a.note_refused_documents();
    assert_eq!(a.sync_problem_lines().len(), shown, "once, however many frames and openings");
}

#[test]
fn however_the_refusals_arrive_at_most_thirty_two_folders_are_named_and_the_rest_counted_once() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new("limit");
    let mut a = app(&scratch);
    let file = a.session.path.clone().unwrap();
    let root = mailcraft_engine::store::dav_dir(&file);
    let stuck = |n: usize| root.join(format!("{n}.gone-1-2-3"));
    std::fs::create_dir_all(root.join("probe")).unwrap();
    std::fs::set_permissions(root.join("probe"), std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::File::create(root.join("probe").join("x")).is_ok() {
        eprintln!("SKIPPED: permissions don't bind this user (the superuser)");
        return;
    }
    let refuse = |range: std::ops::Range<usize>| {
        for n in range {
            std::fs::create_dir_all(stuck(n)).unwrap();
            std::fs::write(stuck(n).join("doc"), "d").unwrap();
            std::fs::set_permissions(stuck(n), std::fs::Permissions::from_mode(0o555)).unwrap();
        }
    };
    for range in [0..20, 20..40] {
        refuse(range);
        mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&file));
        mailcraft_engine::dav_raw::settle();
        a.note_refused_documents();
    }
    let lines = a.sync_problem_lines();
    let named = lines.iter().filter(|l| l.contains("gone-1-2-3")).count();
    assert_eq!(named, 32, "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("8 more folders")), "{lines:?}");
    mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&file));
    mailcraft_engine::dav_raw::settle();
    a.note_refused_documents();
    assert_eq!(a.sync_problem_lines(), lines, "the same folders refused again change nothing");
}

/// A mailbox file that opens, and a session that has `stuck` refused in its `.dav`.
fn with_a_refusal(scratch: &Scratch) -> (MailApp, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let mut a = app(scratch);
    let file = a.session.path.clone().unwrap();
    mailcraft_engine::store::save(&file, &a.session.mailbox).unwrap();
    mailcraft_engine::store::save(&scratch.0.join("other.mailcraft"), &a.session.mailbox).unwrap();
    let stuck = mailcraft_engine::store::dav_dir(&file).join("5.gone-1-2-3");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("doc"), "d").unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::File::create(stuck.join("probe")).is_ok() {
        eprintln!("SKIPPED: permissions don't bind this user (the superuser)");
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
        return (a, std::path::PathBuf::new());
    }
    mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&file));
    mailcraft_engine::dav_raw::settle();
    a.note_refused_documents();
    assert!(a.has_sync_problems());
    (a, file)
}

#[test]
fn another_mailbox_opened_takes_the_last_ones_refusals_off_the_list() {
    let scratch = Scratch::new("cleared");
    let (mut a, file) = with_a_refusal(&scratch);
    if file.as_os_str().is_empty() {
        return;
    }
    a.execute("file.open", json!({"path": scratch.0.join("other.mailcraft").to_string_lossy()})).unwrap();
    assert!(!a.has_sync_problems(), "a different mailbox starts with none of the last one's");
    let (mut b, file) = with_a_refusal(&Scratch::new("cleared-new"));
    assert!(!file.as_os_str().is_empty());
    b.execute("file.new", json!({})).unwrap();
    assert!(!b.has_sync_problems(), "so does a new one");
}

#[test]
fn the_same_mailbox_opened_again_keeps_what_was_said_which_nothing_else_will_say_again() {
    let scratch = Scratch::new("kept");
    let (mut a, file) = with_a_refusal(&scratch);
    if file.as_os_str().is_empty() {
        return;
    }
    a.execute("file.open", json!({"path": file.to_string_lossy()})).unwrap();
    assert!(a.has_sync_problems());
}

#[test]
fn the_same_folder_refused_again_after_a_change_of_language_is_not_counted_again() {
    let scratch = Scratch::new("language");
    let (mut a, file) = with_a_refusal(&scratch);
    if file.as_os_str().is_empty() {
        return;
    }
    let said = a.sync_problem_lines();
    a.session.interface_language = mailcraft_i18n::Lang::French;
    mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&file));
    mailcraft_engine::dav_raw::settle();
    a.note_refused_documents();
    assert_eq!(a.sync_problem_lines(), said, "the same folder is the same, in any language");
}

#[test]
fn a_frame_takes_a_refusal_found_after_the_last_one() {
    let scratch = Scratch::new("frame");
    let (a, file) = with_a_refusal(&scratch);
    if file.as_os_str().is_empty() {
        return;
    }
    let mut a = a;
    a.sync_problems.clear();
    a.refused_docs = crate::RefusedReport::default();
    let mut h =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            a,
        );
    h.step();
    mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&file));
    mailcraft_engine::dav_raw::settle();
    h.step();
    assert!(h.state().has_sync_problems(), "the frame took it");
}

/// The same mailbox reopened by another spelling of its path keeps what was said, and its
/// folders, given back under that spelling, are not counted again (#3059 review).
#[test]
fn the_same_folder_under_another_spelling_of_the_path_is_not_counted_again() {
    let scratch = Scratch::new("spelling");
    let (mut a, file) = with_a_refusal(&scratch);
    if file.as_os_str().is_empty() {
        return;
    }
    let said = a.sync_problem_lines();
    let here = std::env::current_dir().unwrap();
    let up: std::path::PathBuf = here.components().skip(1).map(|_| "..").collect();
    let relative = up.join(file.strip_prefix("/").unwrap());
    assert_ne!(relative, file);
    a.execute("file.open", json!({"path": relative.to_string_lossy()})).unwrap();
    mailcraft_engine::dav_raw::retry_removals(&mailcraft_engine::dav_raw::place(&relative));
    mailcraft_engine::dav_raw::settle();
    a.note_refused_documents();
    assert_eq!(a.sync_problem_lines(), said, "the same folder, however its path is spelled");
}

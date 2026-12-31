// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Rules dialog: a new rule spelled out for the command, and rules as people read them.

use super::*;
use mailcraft_model::Condition;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn session() -> Session {
    Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0)
}

fn folder_id(s: &Session, path: &str) -> Id {
    s.mailbox.folders.iter().find(|f| s.mailbox.folder_path(f.id) == path).map(|f| f.id).unwrap()
}

#[test]
fn a_new_rule_is_spelled_out_for_the_command() {
    let mut s = session();
    let mut f = RulesForm::new(&s, &json!({}));
    // The sample has a rule, so the builder starts folded, with one condition and a move to Archive.
    assert!(!f.open && !f.lacks().is_none());
    assert_eq!((f.conds.len(), f.acts.len(), f.first_folder, f.first_category.as_str()), (1, 1, folder_id(&s, "Archive"), "Red category"));
    let receipts = folder_id(&s, "Receipts");
    f.name = "Invoices".into();
    f.conds = vec![
        Cond { kind: When::From, text: "billing".into(), ..Default::default() },
        Cond { kind: When::To, text: "accounts@".into(), ..Default::default() },
        Cond { kind: When::Subject, text: "invoice".into(), ..Default::default() },
        Cond { kind: When::Body, text: "amount due".into(), ..Default::default() },
        Cond { kind: When::Attachment, text: "left over".into(), ..Default::default() },
    ];
    f.acts = vec![
        Act { kind: Do::Move, folder: receipts, ..f.fresh_action() },
        Act { kind: Do::Categorize, category: "Green category".into(), ..f.fresh_action() },
        Act { kind: Do::Flag, ..f.fresh_action() },
        Act { kind: Do::MarkRead, ..f.fresh_action() },
        Act { kind: Do::SetImportance, importance: Importance::Low, ..f.fresh_action() },
    ];
    f.stop = true;
    assert!(f.lacks().is_none());
    let (command, params) = f.command();
    assert_eq!(command, "rules.add");
    assert_eq!(
        params,
        json!({
            "name": "Invoices",
            // For the mail of the account in view (#566).
            "account": s.mailbox.folder(s.view.folder).unwrap().account,
            "conditions": [
                {"type": "fromContains", "value": "billing"}, {"type": "toContains", "value": "accounts@"},
                {"type": "subjectContains", "value": "invoice"}, {"type": "bodyContains", "value": "amount due"}, {"type": "hasAttachment"},
            ],
            "actions": [
                {"type": "moveTo", "value": receipts}, {"type": "categorize", "value": "Green category"},
                {"type": "flag"}, {"type": "markRead"}, {"type": "setImportance", "value": "low"},
            ],
            "stop": true,
        })
    );
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    let rule = s.mailbox.rules.iter().find(|r| r.id == id).unwrap();
    assert!(rule.enabled && rule.stop);
    assert_eq!(
        describe(&s.mailbox, rule),
        "When from contains \"billing\" and recipient contains \"accounts@\" and subject contains \"invoice\" and body contains \"amount due\" and has an attachment: \
         move it to Receipts, categorize it as \"Green category\", flag it, mark it as read, set importance to low"
    );
    // The other kinds.
    f.conds = vec![Cond { kind: When::Importance, ..Default::default() }];
    f.acts = vec![Act { kind: Do::Delete, ..f.fresh_action() }];
    assert_eq!(
        f.command().1,
        json!({"name": "Invoices", "account": f.account, "conditions": [{"type": "importance", "value": "high"}], "actions": [{"type": "delete"}], "stop": true})
    );
    // Starting over.
    f.reset();
    assert_eq!(
        (f.name.as_str(), f.stop, f.conds.as_slice(), f.acts.as_slice()),
        ("", false, [Cond::default()].as_slice(), [f.fresh_action()].as_slice())
    );
}

#[test]
fn add_waits_for_what_a_rule_needs() {
    let s = session();
    let mut f = RulesForm::new(&s, &json!({}));
    f.name = "News".into();
    assert!(!f.lacks().is_none());
    f.conds[0].text = " digest ".into();
    assert!(f.lacks().is_none());
    // Several words, set apart by semicolons; none but semicolons is none.
    f.conds[0].text = " ; ;".into();
    assert!(!f.lacks().is_none());
    f.conds[0].text = "digest; ".into();
    assert!(f.lacks().is_none());
    // A move needs a folder, Categorize a category.
    f.acts[0].folder = 0;
    assert!(!f.lacks().is_none());
    f.acts[0].kind = Do::Categorize;
    assert!(f.lacks().is_none());
    f.acts[0].category.clear();
    assert!(!f.lacks().is_none());
    f.acts[0].kind = Do::Flag;
    assert!(f.lacks().is_none());
    // Conditions that take no text.
    f.conds = vec![Cond { kind: When::Attachment, ..Default::default() }, Cond { kind: When::Importance, ..Default::default() }];
    assert!(f.lacks().is_none());
    f.name = " ".into();
    assert!(!f.lacks().is_none());
    // On an empty mailbox the builder is unfolded: there is nothing else to show.
    assert!(RulesForm::new(&Session::empty(), &json!({})).open);
}

#[test]
fn rules_and_folders_read_as_people_know_them() {
    let mut s = session();
    let account = account_in_view(&s);
    let paths: Vec<String> = folder_choices(&s.mailbox, account).into_iter().map(|f| f.1).collect();
    assert_eq!(
        paths,
        ["Inbox", "Inbox/Projects", "Inbox/Projects/Atlas", "Drafts", "Sent Items", "Deleted Items", "Archive", "Junk Email", "Outbox", "Receipts"]
    );
    assert!(folder_choices(&s.mailbox, 999_999).is_empty());
    let atlas = folder_id(&s, "Inbox/Projects/Atlas");
    let rule = Rule {
        conditions: vec![Condition::SubjectContains(vec!["Atlas".into()])],
        actions: vec![Action::MoveTo(atlas), Action::MarkRead],
        account,
        ..Default::default()
    };
    assert_eq!(describe(&s.mailbox, &rule), "When subject contains \"Atlas\": move it to Inbox/Projects/Atlas, mark it as read");
    // A rule for every account's mail, shown under each account, names whose folder it is.
    let every = Rule { account: 0, ..rule.clone() };
    let who = s.mailbox.account(account).unwrap().email.clone();
    assert_eq!(describe(&s.mailbox, &every), format!("When subject contains \"Atlas\": move it to Inbox/Projects/Atlas - {who}, mark it as read"));
    // The folder went away.
    let gone = Rule { actions: vec![Action::MoveTo(999_999)], ..rule };
    assert_eq!(describe(&s.mailbox, &gone), "When subject contains \"Atlas\": move it to a folder that is gone");
    // The rule the sample comes with.
    let first = s.mailbox.rules.first().cloned().unwrap();
    assert_eq!(describe(&s.mailbox, &first), "When from contains \"harborbooks\": categorize it as \"Purple category\"");
    // Hostile text in a rule is the command's to cut down.
    let junk = "\u{0}\u{202e}é\n".repeat(40_000);
    let mut f = RulesForm::new(&s, &json!({}));
    f.name.clone_from(&junk);
    f.acts[0] = Act { kind: Do::Categorize, category: "Purple category".into(), ..f.fresh_action() };
    // A word longer than a rule keeps is refused, not cut: a part of it is found in more mail.
    f.conds[0].text.clone_from(&junk);
    let (command, params) = f.command();
    assert!(s.run(command, &params).is_err());
    // As many hostile words as a condition takes, each as long as one can be.
    let word = "\u{0}\u{202e}é".repeat(66);
    f.conds[0].text = (10..30).map(|i| format!("{word}{i}")).collect::<Vec<_>>().join("; ");
    // A category's name longer than a category keeps is refused, not cut: the rule would put on
    // another category than the one named (the dialog offers the names on the list).
    f.acts[0].category.clone_from(&junk);
    let (command, params) = f.command();
    assert!(s.run(command, &params).is_err());
    f.acts[0].category = "Purple category".into();
    let (command, params) = f.command();
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    let rule = s.mailbox.rules.iter().find(|r| r.id == id).cloned().unwrap();
    assert!(rule.name.chars().count() <= mailcraft_model::MAX_NAME);
    assert!(shown(&describe(&s.mailbox, &rule), 600).chars().count() <= 601);
}

/// Switching "Rules for" to another account in the dialog itself: the move and the copy into
/// the first account's folders go to the new account's first folder, a move into a third
/// account's folder stays, and the rule is for the new account's mail (#566).
#[test]
fn switching_rules_for_in_the_dialog_moves_its_actions_folders_along() {
    let mut s = Session::empty();
    let [a, b, c] = ["a@example.org", "b@example.org", "c@example.org"]
        .map(|email| s.run("account.add", &json!({"email": email})).unwrap()["id"].as_u64().unwrap());
    let a_folder = s.mailbox.add_folder(a, None, "Kept A").unwrap();
    let c_folder = s.mailbox.add_folder(c, None, "Kept C").unwrap();
    let mut f = RulesForm::new(&s, &json!({}));
    f.choose(&s.mailbox, a);
    f.acts = vec![
        Act { kind: Do::Move, folder: a_folder, ..f.fresh_action() },
        Act { kind: Do::Copy, folder: a_folder, ..f.fresh_action() },
        Act { kind: Do::Copy, folder: c_folder, ..f.fresh_action() },
    ];
    f.choose(&s.mailbox, b);
    let first = s.mailbox.folder_of_kind(b, FolderKind::Archive).unwrap();
    let folders: Vec<Id> = f.acts.iter().map(|x| x.folder).collect();
    assert_eq!(folders, [first, first, c_folder]);
    assert_eq!(f.account, b);
}

/// Always Move Messages From This Sender names the rule after the folder; switching "Rules for"
/// moves the rule's mail to the other account's folder, and the name says that folder too,
/// unless the owner wrote one of their own.
#[test]
fn an_always_move_name_follows_the_folder_when_rules_for_is_switched() {
    let mut s = Session::empty();
    let [a, b] = ["a@example.org", "b@example.org"].map(|email| s.run("account.add", &json!({"email": email})).unwrap()["id"].as_u64().unwrap());
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let projects = s.mailbox.add_folder(a, None, "Projects").unwrap();
    let from = mailcraft_model::Address::new("Alice", "alice@example.org");
    let m = s.mailbox.add_message(mailcraft_model::Message { folder: inbox, account: a, from, ..Default::default() }).unwrap();
    for own in [false, true] {
        let mut f = RulesForm::new(&s, &json!({"folder": projects, "id": m}));
        assert_eq!(f.name, "Alice to Projects");
        if own {
            f.name = "Alice's mail".into();
        }
        f.choose(&s.mailbox, b);
        let archive = s.mailbox.folder_of_kind(b, FolderKind::Archive).unwrap();
        assert_eq!(f.acts[0].folder, archive);
        assert_eq!(f.name, if own { "Alice's mail" } else { "Alice to Archive" });
    }
}

/// #2276: Always Move Messages From on a message in an online archive fills the New rule in for
/// the archive's owner, whose rules are the archive's, with the archive's folder to run it over;
/// added, it runs there, as one made from the owner's own mail runs over theirs.
#[test]
fn always_move_from_an_online_archives_mail_fills_in_its_owners_rule() {
    let mut s = Session::empty();
    let ews = json!({"url": "https://mail.corp.example/EWS/Exchange.asmx"});
    let owner = s.run("account.add", &json!({"email": "ada@corp.example", "kind": "exchange", "ews": ews})).unwrap()["id"].as_u64().unwrap();
    let archive = s.mailbox.add_archive(owner).unwrap();
    let old = s.mailbox.add_folder(archive, None, "2019").unwrap();
    let kept = s.mailbox.add_folder(owner, None, "Kept").unwrap();
    let from = mailcraft_model::Address::new("Kit", "kit@example.org");
    let m = s.mailbox.add_message(mailcraft_model::Message { folder: old, account: archive, from, ..Default::default() }).unwrap();
    s.view.folder = old;
    let f = RulesForm::new(&s, &json!({"folder": kept, "id": m}));
    assert_eq!((f.account, f.name.as_str()), (owner, "Kit to Kept"));
    assert_eq!(f.run_in.as_ref().map(|(folder, _)| *folder), Some(old));
    assert!(f.then_run);
    let (command, params) = f.command();
    let rule = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.mailbox.rules.iter().find(|r| r.id == rule).map(|r| r.account), Some(owner));
    assert_eq!(s.run("rules.run", &json!({"folder": old, "id": rule})).unwrap()["matched"], 1);
}

/// #2276, CodeRabbit on #2308: the Rules window's Run Rules Now, showing the rules of an online
/// archive's owner, runs them over the archive's folder in view, as they run there from the
/// ribbon; over another account's, its own Inbox.
#[test]
fn run_rules_now_in_the_rules_window_runs_the_owners_rules_over_the_archive_in_view() {
    let mut s = Session::empty();
    let ews = json!({"url": "https://mail.corp.example/EWS/Exchange.asmx"});
    let owner = s.run("account.add", &json!({"email": "ada@corp.example", "kind": "exchange", "ews": ews})).unwrap()["id"].as_u64().unwrap();
    let other = s.run("account.add", &json!({"email": "kit@corp.example", "kind": "exchange", "ews": ews})).unwrap()["id"].as_u64().unwrap();
    let archive = s.mailbox.add_archive(owner).unwrap();
    let old = s.mailbox.add_folder(archive, None, "2019").unwrap();
    let mb = &s.mailbox;
    let (inbox, theirs) = (mb.folder_of_kind(owner, FolderKind::Inbox), mb.folder_of_kind(other, FolderKind::Inbox));
    assert_eq!(RulesForm::run_rules_now_over(mb, owner, old), Some(old));
    assert_eq!(RulesForm::run_rules_now_over(mb, other, old), theirs);
    assert_eq!(RulesForm::run_rules_now_over(mb, owner, theirs.unwrap()), inbox);
}

/// CodeRabbit on #786: All accounts' rules, run from the Rules window with a shared mailbox's
/// folder in view, run over the default account's Inbox; with that account having no Inbox (a
/// server's listing took it away), over none, never another account's folder in its place.
#[test]
fn all_accounts_rules_run_over_the_default_inbox_or_none() {
    let mut s = Session::empty();
    let mine = s.run("account.add", &json!({"email": "ada@corp.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let shared = s.mailbox.add_shared_mailbox(mine, "team@corp.example").unwrap();
    let theirs = s.mailbox.folder_of_kind(shared, FolderKind::Inbox).unwrap();
    let inbox = s.mailbox.folder_of_kind(mine, FolderKind::Inbox).unwrap();
    assert!(!s.mailbox.rules_reach(shared));
    assert_eq!(RulesForm::run_rules_now_over(&s.mailbox, 0, theirs), Some(inbox));
    s.mailbox.folders.retain(|f| f.id != inbox);
    assert!(s.mailbox.inbox().is_some(), "the mailbox's own fallback gives some folder");
    assert_eq!(RulesForm::run_rules_now_over(&s.mailbox, 0, theirs), None);
}

/// #2276: Manage Rules with a folder of an online archive in view opens on the rules of the
/// archive's owner, which are the archive's, and not on the first account added.
#[test]
fn manage_rules_with_an_online_archive_in_view_opens_on_its_owners_rules() {
    let mut s = Session::empty();
    let ews = json!({"url": "https://mail.corp.example/EWS/Exchange.asmx"});
    let first = s.run("account.add", &json!({"email": "kit@example.org"})).unwrap()["id"].as_u64().unwrap();
    let owner = s.run("account.add", &json!({"email": "ada@corp.example", "kind": "exchange", "ews": ews})).unwrap()["id"].as_u64().unwrap();
    let archive = s.mailbox.add_archive(owner).unwrap();
    s.view.folder = s.mailbox.add_folder(archive, None, "2019").unwrap();
    assert_eq!(rule_accounts(&s.mailbox).first().map(|(id, _)| *id), Some(first), "another account comes first");
    assert_eq!(RulesForm::new(&s, &json!({})).account, owner);
}

#[test]
fn a_rule_opened_to_edit_is_saved_as_it_was_with_its_exceptions_and_alert() {
    let mut s = session();
    let archive = folder_id(&s, "Archive");
    let made = json!({
        "name": "Kept", "stop": true, "alert": true,
        "conditions": [
            {"type": "from", "value": ["a@example.org", "b@example.org"]},
            {"type": "sizeBetween", "value": {"min": 1, "max": 50}},
            {"type": "sensitivity", "value": "private"},
        ],
        "exceptions": [{"type": "subjectContains", "value": "re"}, {"type": "flagged"}],
        "actions": [{"type": "copyTo", "value": archive}, {"type": "flagFor", "value": "today"}],
    });
    let id = s.run("rules.add", &made).unwrap()["id"].as_u64().unwrap();
    let before = s.mailbox.rules.iter().find(|r| r.id == id).cloned().unwrap();
    assert!(RulesForm::can_edit(&before));
    let f = RulesForm::new(&s, &json!({"edit": id}));
    assert!(f.is_editing() && f.open);
    let (command, params) = f.command();
    assert_eq!(command, "rules.edit");
    s.run(command, &params).unwrap();
    assert_eq!(s.mailbox.rules.iter().find(|r| r.id == id), Some(&before));
    // Taking the exceptions and the alert away is a change an edit carries too.
    let mut f = f;
    f.unless.clear();
    f.alert = false;
    let (command, params) = f.command();
    s.run(command, &params).unwrap();
    let after = s.mailbox.rules.iter().find(|r| r.id == id).unwrap();
    assert!(after.exceptions.is_empty() && !after.alert);
}

#[test]
fn a_word_with_a_semicolon_is_not_shown_in_the_builder() {
    let rule = Rule { account: 1, conditions: vec![Condition::SubjectContains(vec!["a;b".into()])], ..Default::default() };
    assert!(!RulesForm::can_edit(&rule));
}

// #1177 review. Invariant: Save sends exactly what the builder shows, for the rule it shows.

#[test]
fn an_edited_rule_says_where_it_is_to_be_kept() {
    let mut s = session();
    let account = s.mailbox.folder(s.view.folder).unwrap().account;
    let archive = folder_id(&s, "Archive");
    let made = json!({"name": "Here", "account": account, "server": false,
        "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "moveTo", "value": archive}]});
    let id = s.run("rules.add", &made).unwrap()["id"].as_u64().unwrap();
    let mut f = RulesForm::new(&s, &json!({"edit": id}));
    assert_eq!(f.command().1["server"], json!(false));
    // "Keep on the server" ticked: the edit says so.
    f.server = true;
    assert_eq!(f.command().1["server"], json!(true));
}

#[test]
fn another_account_in_rules_for_ends_the_edit() {
    let mut s = session();
    let [a, b] = ["a@example.org", "b@example.org"].map(|email| s.run("account.add", &json!({"email": email})).unwrap()["id"].as_u64().unwrap());
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let made = json!({"name": "A's", "account": a, "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "moveTo", "value": inbox}]});
    let id = s.run("rules.add", &made).unwrap()["id"].as_u64().unwrap();
    let mut f = RulesForm::new(&s, &json!({"edit": id}));
    assert!(f.is_editing());
    f.choose(&s.mailbox, b);
    assert!(!f.is_editing(), "a's rule is not saved from b's list");
    assert_ne!(f.command().1.get("id"), Some(&json!(id)));
}

#[test]
fn a_rule_whose_folder_is_gone_is_shown_so_and_not_saved_until_one_is_chosen() {
    let mut s = session();
    let account = s.mailbox.folder(s.view.folder).unwrap().account;
    let gone = s.mailbox.add_folder(account, None, "Old projects").unwrap();
    let made = json!({"name": "Old", "account": account, "server": false,
        "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "moveTo", "value": gone}]});
    let id = s.run("rules.add", &made).unwrap()["id"].as_u64().unwrap();
    s.mailbox.folders.retain(|f| f.id != gone);
    let mut f = RulesForm::new(&s, &json!({"edit": id}));
    assert_eq!(f.acts[0].folder, gone, "not swapped for another folder");
    assert!(f.lacks().is_some(), "not saved while the folder is gone");
    f.acts[0].folder = folder_id(&s, "Archive");
    assert!(f.lacks().is_none());
}

#[test]
fn a_rule_for_every_account_is_not_opened_to_edit() {
    let rule = Rule { account: 0, conditions: vec![Condition::SubjectContains(vec!["x".into()])], ..Default::default() };
    assert!(!RulesForm::can_edit(&rule));
}

/// #1177 third review: a rule the server has whose parts aren't known here yet is edited once
/// the next look has read them.
#[test]
fn a_server_rule_with_no_baseline_yet_is_not_opened_to_edit() {
    let server = mailcraft_model::ServerRule { id: "r1".into(), ..Default::default() };
    let mut rule = Rule { account: 1, conditions: vec![Condition::SubjectContains(vec!["x".into()])], server: Some(server), ..Default::default() };
    assert!(!RulesForm::can_edit(&rule));
    rule.server.as_mut().unwrap().synced_conditions = rule.conditions.clone();
    assert!(RulesForm::can_edit(&rule));
}

// #1177 fourth review. Invariant: a save changes only the parts the owner changed in the editor,
// and keeps the rule where the builder says it will be.

#[test]
fn a_save_keeps_what_changed_in_the_rule_while_the_editor_was_open() {
    let mut s = session();
    let account = s.mailbox.folder(s.view.folder).unwrap().account;
    let (archive, inbox) = (folder_id(&s, "Archive"), s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap());
    let made = json!({"name": "Old", "account": account, "server": false,
        "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "moveTo", "value": archive}]});
    let id = s.run("rules.add", &made).unwrap()["id"].as_u64().unwrap();
    let mut f = RulesForm::new(&s, &json!({"edit": id}));
    // Meanwhile another command sends its mail elsewhere.
    s.run("rules.edit", &json!({"id": id, "actions": [{"type": "moveTo", "value": inbox}]})).unwrap();
    f.name = "New".to_string();
    let (command, params) = f.saved(None);
    assert_eq!(command, "rules.edit");
    for part in ["conditions", "exceptions", "actions", "stop", "alert"] {
        assert!(params.get(part).is_none(), "{part} wasn't changed in the editor: {params}");
    }
    s.run(command, &params).unwrap();
    let r = s.mailbox.rules.iter().find(|r| r.id == id).unwrap();
    assert_eq!((r.name.as_str(), &r.actions), ("New", &vec![mailcraft_model::Action::MoveTo(inbox)]));
}

#[test]
fn a_save_says_the_rule_runs_here_when_the_builder_says_the_server_cant_keep_it() {
    let mut s = session();
    let account = s.mailbox.folder(s.view.folder).unwrap().account;
    let archive = folder_id(&s, "Archive");
    let made = json!({"name": "R", "account": account,
        "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "moveTo", "value": archive}]});
    let id = s.run("rules.add", &made).unwrap()["id"].as_u64().unwrap();
    let mut f = RulesForm::new(&s, &json!({"edit": id}));
    f.server = true;
    let can = ("a@example.org".to_string(), None);
    assert_eq!(f.saved(Some(&can)).1["server"], json!(true));
    let cannot = ("a@example.org".to_string(), Some(NotOnServer::Flag));
    assert_eq!(f.saved(Some(&cannot)).1["server"], json!(false), "the builder says it runs on this computer");
}

#[test]
fn a_save_keeps_where_the_rule_was_moved_while_the_editor_was_open() {
    let mut s = session();
    let account = s.mailbox.folder(s.view.folder).unwrap().account;
    let archive = folder_id(&s, "Archive");
    let made = json!({"name": "Old", "account": account, "server": false,
        "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "moveTo", "value": archive}]});
    let id = s.run("rules.add", &made).unwrap()["id"].as_u64().unwrap();
    let mut f = RulesForm::new(&s, &json!({"edit": id}));
    f.name = "New".to_string();
    let can = ("a@example.org".to_string(), None);
    assert!(f.saved(Some(&can)).1.get("server").is_none(), "where it is kept wasn't changed in the editor");
    let cannot = ("a@example.org".to_string(), Some(NotOnServer::Flag));
    assert_eq!(f.saved(Some(&cannot)).1["server"], json!(false));
}

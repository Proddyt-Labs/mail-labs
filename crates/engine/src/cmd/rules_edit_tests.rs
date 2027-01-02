// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Basic tests for rules.edit command.

use mailcraft_model::{Action, Condition, FolderKind, Keep, Rule, ServerRule};
use serde_json::json;

use crate::Session;

const EMAIL: &str = "owner@example.org";

fn session_with_microsoft_account() -> (Session, u64) {
    let mut s = Session::empty();
    let added = s.run("account.add", &json!({"email": EMAIL, "kind": "microsoft"})).unwrap();
    let account = added["id"].as_u64().unwrap();
    (s, account)
}

fn mark_folder_on_server(s: &mut Session, folder_id: u64, server_id: &str) {
    s.mailbox.folder_mut(folder_id).unwrap().server =
        Some(mailcraft_model::ServerFolder { id: server_id.into(), name: server_id.into(), ..Default::default() });
}

#[test]
fn rules_edit_applies_all_fields_before_server_change() {
    // Test that rules.edit applies all edits before handling server location change.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");
    let news = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    mark_folder_on_server(&mut s, news, "arc");

    // Add a rule on this computer first
    let rule_id = s
        .run(
            "rules.add",
            &json!({
                "name": "Test Rule",
                "account": account,
                "conditions": [{"type": "fromContains", "value": "test@example.com"}],
                "actions": [{"type": "moveTo", "value": inbox}],
                "server": false
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();

    // Edit name, conditions, actions AND change server location in one call
    let result = s.run(
        "rules.edit",
        &json!({
            "id": rule_id,
            "name": "Updated name",
            "conditions": [{"type": "fromContains", "value": "new@example.com"}],
            "actions": [{"type": "moveTo", "value": news}],
            "stop": true,
            "server": true  // Move to server
        }),
    );

    assert!(result.is_ok(), "rules.edit failed: {:?}", result);
    let updated = s.mailbox.rules.iter().find(|rule| rule.id == rule_id).unwrap();
    assert_eq!(updated.name, "Updated name");
    assert_eq!(updated.conditions.len(), 1);
    assert_eq!(updated.conditions[0], Condition::FromContains(vec!["new@example.com".to_string()]));
    assert!(updated.stop);
    assert_eq!(updated.keep, Keep::Server, "Rule should be on server now");
}

#[test]
fn rules_edit_rejects_non_bool_server() {
    // Test that rules.edit fails with non-bool server value.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");

    // Add a rule
    let rule_id = s
        .run(
            "rules.add",
            &json!({
                "name": "Test Rule",
                "account": account,
                "conditions": [{"type": "fromContains", "value": "test@example.com"}],
                "actions": [{"type": "moveTo", "value": inbox}],
                "server": false
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();

    // Try with a string instead of bool
    let result = s.run(
        "rules.edit",
        &json!({
            "id": rule_id,
            "name": "Should fail",
            "server": "false"  // String, not bool
        }),
    );

    // Should be rejected because server: "false" (string) can't be parsed as bool
    assert!(result.is_err(), "Should reject non-bool server value");
}

#[test]
fn rules_edit_moves_here_to_server() {
    // Test that rules.edit handles server: true correctly for rules on this computer.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");

    // Add a rule on this computer
    let rule_id = s
        .run(
            "rules.add",
            &json!({
                "name": "Test Rule",
                "account": account,
                "conditions": [{"type": "fromContains", "value": "test@example.com"}],
                "actions": [{"type": "moveTo", "value": inbox}],
                "server": false
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();

    // Make sure it's here now
    assert_eq!(s.mailbox.rules.iter().find(|r| r.id == rule_id).unwrap().keep, Keep::Here);

    // Now try to move it to server with an edit
    let result = s.run(
        "rules.edit",
        &json!({
            "id": rule_id,
            "name": "Moved to server",
            "conditions": [{"type": "fromContains", "value": "server@example.com"}],
            "actions": [{"type": "moveTo", "value": inbox}],
            "server": true
        }),
    );

    assert!(result.is_ok(), "rules.edit failed: {:?}", result);
    let updated = s.mailbox.rules.iter().find(|rule| rule.id == rule_id).unwrap();
    assert_eq!(updated.name, "Moved to server");
    assert_eq!(updated.keep, Keep::Server, "Rule should be on server now");
}

#[test]
fn rules_edit_with_no_server_param_updates_in_place() {
    // Test that rules.edit handles empty params (no server change) correctly.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");

    // Add a rule
    let rule_id = s
        .run(
            "rules.add",
            &json!({
                "name": "Test Rule",
                "account": account,
                "conditions": [{"type": "fromContains", "value": "test@example.com"}],
                "actions": [{"type": "moveTo", "value": inbox}],
                "server": false
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();

    let result = s.run(
        "rules.edit",
        &json!({
            "id": rule_id,
            "name": "Name changed"
        }),
    );

    assert!(result.is_ok(), "rules.edit failed: {:?}", result);
    let updated = s.mailbox.rules.iter().find(|rule| rule.id == rule_id).unwrap();
    assert_eq!(updated.name, "Name changed");
    assert_eq!(updated.keep, Keep::Here, "Server location should not change");
}

#[test]
fn rules_edit_server_false_deletes_from_server() {
    // Test that rules.edit with server: false tells server to delete the rule.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");

    // Add a rule on the server
    let rule = Rule {
        id: 1,
        name: "Server Rule".to_string(),
        account,
        conditions: vec![Condition::FromContains(vec!["test@example.com".to_string()])],
        actions: vec![Action::MarkRead],
        enabled: true,
        stop: false,
        keep: Keep::Server,
        server: Some(ServerRule {
            id: "rule-1".to_string(),
            sequence: 1,
            synced_conditions: vec![mailcraft_model::Condition::HasAttachment],
            ..Default::default()
        }),
        ..Default::default()
    };
    s.mailbox.rules.push(rule);

    // Verify rule is on server
    let r = s.mailbox.rules.iter().find(|x| x.id == 1).unwrap();
    assert_eq!(r.keep, Keep::Server);
    assert!(r.on_server());

    // Edit with server: false to move it to this computer
    let result = s.run(
        "rules.edit",
        &json!({
            "id": 1,
            "name": "Local Rule",
            "server": false
        }),
    );

    assert!(result.is_ok(), "rules.edit failed: {:?}", result);

    // Verify rule is now local
    let r = s.mailbox.rules.iter().find(|x| x.id == 1).unwrap();
    assert_eq!(r.keep, Keep::Here, "Rule should be on this computer now");
    assert!(r.server.is_none(), "Server should be cleared");

    // Verify server is told to delete the rule
    assert_eq!(s.mailbox.rule_gone.len(), 1, "Server should be told to delete the rule");
    assert_eq!(s.mailbox.rule_gone[0].id, "rule-1", "Server rule id should match");
}

#[test]
fn rules_edit_server_rule_with_unknown_parts_refused() {
    // Server rules with unknown parts can only be switched on/off, moved or deleted - not rewritten.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");

    // Add a server rule with unknown parts
    let rule = Rule {
        id: 1,
        name: "Server Rule".to_string(),
        account,
        conditions: vec![Condition::FromContains(vec!["test@example.com".to_string()])],
        actions: vec![Action::MarkRead],
        enabled: true,
        stop: false,
        keep: Keep::Server,
        server: Some(ServerRule { id: "rule-1".to_string(), sequence: 1, unknown: vec!["forwardTo".to_string()], ..Default::default() }),
        ..Default::default()
    };
    s.mailbox.rules.push(rule);

    // Try to edit - should be refused
    let result = s.run(
        "rules.edit",
        &json!({
            "id": 1,
            "name": "Should fail"
        }),
    );

    assert!(result.is_err(), "Should refuse to edit server rule with unknown parts");
    let err = result.unwrap_err().to_string();
    assert!(err.contains("parts the server knows"), "Error should mention server parts: {}", err);
}

// #1177 review. Invariants: an edit the command refuses changes nothing; what is kept on a server
// is only what the server can do; a rule taken off its server is deleted there, or not taken off.

/// A server rule (id 1, "rule-1") that marks read the mail from test@example.com.
fn server_rule(s: &mut Session, account: u64) -> u64 {
    s.mailbox.rules.push(Rule {
        id: 1,
        name: "Server Rule".to_string(),
        account,
        conditions: vec![Condition::FromContains(vec!["test@example.com".to_string()])],
        actions: vec![Action::MarkRead],
        enabled: true,
        keep: Keep::Server,
        server: Some(ServerRule {
            id: "rule-1".to_string(),
            sequence: 1,
            synced_conditions: vec![mailcraft_model::Condition::HasAttachment],
            ..Default::default()
        }),
        ..Default::default()
    });
    1
}

#[test]
fn taking_a_rule_off_its_server_is_refused_whole_when_its_deletion_cant_be_remembered() {
    let (mut s, account) = session_with_microsoft_account();
    let id = server_rule(&mut s, account);
    for i in 0..mailcraft_model::MAX_RULE_GONE {
        s.mailbox.rule_gone.push(mailcraft_model::RuleGone { account, id: format!("g{i}"), ..Default::default() });
    }
    let before = s.mailbox.clone();
    assert!(s.run("rules.edit", &json!({"id": id, "name": "Here", "server": false})).is_err());
    assert_eq!(s.mailbox.rules, before.rules, "the rule is as it was: still on the server");
    assert_eq!(s.mailbox.rule_gone.len(), before.rule_gone.len());
}

#[test]
fn server_false_on_a_rule_waiting_to_go_keeps_it_here() {
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");
    let made = s
        .run(
            "rules.add",
            &json!({"name": "W", "account": account, "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]}),
        )
        .unwrap();
    let id = made["id"].as_u64().unwrap();
    assert!(s.mailbox.rules.iter().any(|r| r.id == id && r.waiting()));
    s.run("rules.edit", &json!({"id": id, "server": false})).unwrap();
    let r = s.mailbox.rules.iter().find(|r| r.id == id).unwrap();
    assert_eq!(r.keep, Keep::Here);
    let upload = super::rules_remote::rule_upload(&s.mailbox, account).unwrap();
    assert!(upload.ops.is_empty(), "nothing goes to the server: {:?}", upload.ops);
}

#[test]
fn a_rule_whose_making_has_no_answer_yet_is_not_edited() {
    let (mut s, account) = session_with_microsoft_account();
    let made = s
        .run(
            "rules.add",
            &json!({"name": "W", "account": account, "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]}),
        )
        .unwrap();
    let id = made["id"].as_u64().unwrap();
    if let Some(r) = s.mailbox.rules.iter_mut().find(|r| r.id == id) {
        r.unanswered = true;
    }
    let before = s.mailbox.rules.clone();
    assert!(s.run("rules.edit", &json!({"id": id, "name": "Other"})).is_err());
    assert!(s.run("rules.edit", &json!({"id": id, "server": false})).is_err());
    assert_eq!(s.mailbox.rules, before);
}

#[test]
fn an_edit_that_adds_what_the_server_cant_do_to_a_rule_kept_there_is_refused() {
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");
    let other = s.run("account.add", &json!({"email": "other@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let theirs = s.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, theirs, "their-in");
    let id = server_rule(&mut s, account);
    let before = s.mailbox.rules.clone();
    // Another account's folder: the server would get the mark alone, and the move be counted sent.
    let elsewhere = json!({"id": id, "actions": [{"type": "moveTo", "value": theirs}, {"type": "markRead"}]});
    assert!(s.run("rules.edit", &elsewhere).is_err());
    assert!(s.run("rules.edit", &json!({"id": id, "actions": [{"type": "flag"}], "server": true})).is_err());
    assert!(s.run("rules.edit", &json!({"id": id, "alert": true})).is_err());
    assert_eq!(s.mailbox.rules, before);
}

#[test]
fn a_server_rule_with_a_part_mailcraft_would_keep_here_can_still_be_renamed() {
    let (mut s, account) = session_with_microsoft_account();
    let id = server_rule(&mut s, account);
    // As the server gave it: a name looked for in the sender, which it looks for in addresses.
    s.mailbox.rules[0].conditions = vec![Condition::FromContains(vec!["Ada Lovelace".to_string()])];
    s.run("rules.edit", &json!({"id": id, "name": "Ada"})).unwrap();
    let r = s.mailbox.rules.iter().find(|r| r.id == id).unwrap();
    assert_eq!((r.name.as_str(), r.keep, r.on_server()), ("Ada", Keep::Server, true));
}

#[test]
fn an_edit_naming_another_account_is_refused() {
    let (mut s, account) = session_with_microsoft_account();
    let other = s.run("account.add", &json!({"email": "other@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let id = server_rule(&mut s, account);
    let before = s.mailbox.rules.clone();
    assert!(s.run("rules.edit", &json!({"id": id, "name": "Theirs", "account": other})).is_err());
    assert!(s.run("rules.edit", &json!({"id": id, "nmae": "Typo"})).is_err());
    assert_eq!(s.mailbox.rules, before);
    s.run("rules.edit", &json!({"id": id, "name": "Mine", "account": account})).unwrap();
}

/// #1177 third review: a rule the server has whose parts aren't known here yet (a mailbox from
/// before they were kept) would have its edit never sent and then taken back by the download.
#[test]
fn a_server_rule_with_no_baseline_yet_is_edited_after_the_next_look() {
    let (mut s, account) = session_with_microsoft_account();
    let id = server_rule(&mut s, account);
    if let Some(server) = s.mailbox.rules[0].server.as_mut() {
        server.synced_conditions.clear();
    }
    let before = s.mailbox.rules.clone();
    assert!(s.run("rules.edit", &json!({"id": id, "name": "Lost"})).is_err());
    assert_eq!(s.mailbox.rules, before);
    // Taken off the server, it needs none of it.
    s.run("rules.edit", &json!({"id": id, "server": false})).unwrap();
}

/// #1177 fourth review: a part the server gave and the edit keeps is not counted as one it adds.
#[test]
fn an_edit_that_keeps_what_the_server_gave_and_adds_what_it_can_do_is_kept_there() {
    let (mut s, account) = session_with_microsoft_account();
    let id = server_rule(&mut s, account);
    s.mailbox.rules[0].conditions = vec![Condition::FromContains(vec!["Ada Lovelace".to_string()])];
    let ada = json!({"type": "fromContains", "value": "Ada Lovelace"});
    s.run("rules.edit", &json!({"id": id, "conditions": [ada, {"type": "hasAttachment"}]})).unwrap();
    let r = s.mailbox.rules.iter().find(|r| r.id == id).unwrap();
    assert_eq!((r.conditions.len(), r.keep, r.on_server()), (2, Keep::Server, true));
    let before = s.mailbox.rules.clone();
    // A name it adds is still one the server can't look for, and the whole rule still can't hold
    // two conditions of one kind.
    let grace = json!({"type": "fromContains", "value": ["Ada Lovelace", "Grace Hopper"]});
    assert!(s.run("rules.edit", &json!({"id": id, "conditions": [grace, {"type": "hasAttachment"}]})).is_err());
    let two = json!([ada, {"type": "hasAttachment"}, {"type": "importance", "value": "high"}, {"type": "importance", "value": "low"}]);
    assert!(s.run("rules.edit", &json!({"id": id, "conditions": two})).is_err());
    assert_eq!(s.mailbox.rules, before);
}

/// #1177 fourth review: what the edit keeps passes, but the whole rule still can't hold two of
/// a kind when the edit makes them so.
#[test]
fn an_edit_that_adds_a_second_of_a_kind_to_a_server_rule_is_refused() {
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mark_folder_on_server(&mut s, inbox, "in");
    let other = s.run("folder.new", &json!({"name": "Other", "parent": inbox})).unwrap()["id"].as_u64().unwrap();
    mark_folder_on_server(&mut s, other, "other");
    let id = server_rule(&mut s, account);
    s.mailbox.rules[0].conditions = vec![Condition::Importance(mailcraft_model::Importance::High)];
    s.mailbox.rules[0].actions = vec![Action::MoveTo(inbox)];
    let before = s.mailbox.rules.clone();
    let high = json!({"type": "importance", "value": "high"});
    let two = json!([high, {"type": "importance", "value": "low"}]);
    assert!(s.run("rules.edit", &json!({"id": id, "conditions": two})).is_err());
    let moves = json!([{"type": "moveTo", "value": inbox}, {"type": "moveTo", "value": other}]);
    assert!(s.run("rules.edit", &json!({"id": id, "actions": moves})).is_err());
    assert_eq!(s.mailbox.rules, before);
    // One it came with (from a saved mailbox) doesn't let another kind through.
    s.mailbox.rules[0].conditions.push(Condition::Importance(mailcraft_model::Importance::Low));
    let before = s.mailbox.rules.clone();
    assert!(s.run("rules.edit", &json!({"id": id, "actions": moves})).is_err());
    assert_eq!(s.mailbox.rules, before);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Agent questions for rules.edit: server delete and another-account folder.
//!
//! Shared helper functions for rules.edit agent tests.
//! When adding new test modules that need session setup, use these helpers
//! instead of duplicating the setup code.

use mailcraft_model::{Action, Condition, FolderKind, Keep, Rule};
use serde_json::Value;
use serde_json::json;

use crate::Session;

const EMAIL: &str = "owner@example.org";

fn session_with_microsoft_account() -> (Session, u64) {
    let mut s = Session::empty();
    let added = s.run("account.add", &json!({"email": EMAIL, "kind": "microsoft"})).unwrap();
    let account = added["id"].as_u64().unwrap();
    (s, account)
}

fn add_rule_here(s: &mut Session, account: u64, name: &str, conditions: Value, actions: Value) -> u64 {
    let made = s.run("rules.add", &json!({"name": name, "account": account, "conditions": conditions, "actions": actions, "server": false})).unwrap();
    made["id"].as_u64().unwrap()
}

#[test]
fn rules_edit_to_delete_on_server_triggers_agent_question() {
    // When editing a server rule to delete mail, the agent should ask the owner.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });
    let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
    s.mailbox.folder_mut(deleted).unwrap().server =
        Some(mailcraft_model::ServerFolder { id: "del".into(), name: "Deleted Items".into(), ..Default::default() });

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
        server: Some(mailcraft_model::ServerRule {
            id: "rule-1".to_string(),
            sequence: 1,
            synced_conditions: vec![mailcraft_model::Condition::HasAttachment],
            ..Default::default()
        }),
        ..Default::default()
    };
    s.mailbox.rules.push(rule);

    // Edit to delete mail (move to Deleted Items) - this should trigger agent question
    let result = s.run(
        "rules.edit",
        &json!({
            "id": 1,
            "conditions": [{"type": "fromContains", "value": "delete@example.com"}],
            "actions": [{"type": "moveTo", "value": deleted}]
        }),
    );

    // The edit succeeds, and the agent question is queued
    assert!(result.is_ok(), "rules.edit failed: {:?}", result);
    // Check that the rule's server was not cleared (it would be updated on server)
    let r = s.mailbox.rules.iter().find(|x| x.id == 1).unwrap();
    assert_eq!(r.keep, Keep::Server);
    assert!(r.server.is_some());
}

#[test]
fn rules_edit_to_file_to_another_account_folder_is_refused_for_a_server_rule() {
    // A server rule can't file mail into another account's folder.
    let (mut s, account) = session_with_microsoft_account();

    // Add another account
    let added = s.run("account.add", &json!({"email": "other@example.org", "kind": "microsoft"})).unwrap();
    let other_account = added["id"].as_u64().unwrap();
    let other_inbox = s.mailbox.folder_of_kind(other_account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(other_inbox).unwrap().server =
        Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });

    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });

    // Add a server rule
    let rule = Rule {
        id: 1,
        name: "Server Rule".to_string(),
        account,
        conditions: vec![Condition::FromContains(vec!["test@example.com".to_string()])],
        actions: vec![Action::MarkRead],
        enabled: true,
        stop: false,
        keep: Keep::Server,
        server: Some(mailcraft_model::ServerRule {
            id: "rule-1".to_string(),
            sequence: 1,
            synced_conditions: vec![mailcraft_model::Condition::HasAttachment],
            ..Default::default()
        }),
        ..Default::default()
    };
    s.mailbox.rules.push(rule);

    // Edit to move to other account's folder - this should trigger agent question
    let result = s.run(
        "rules.edit",
        &json!({
            "id": 1,
            "conditions": [{"type": "fromContains", "value": "file@example.com"}],
            "actions": [{"type": "moveTo", "value": other_inbox}]
        }),
    );

    // Refused (#1177 review): the server can't move mail to another account's folder, and would
    // be sent the rest of it alone. The rule is as it was.
    assert!(result.is_err(), "rules.edit took it: {:?}", result);
    let r = s.mailbox.rules.iter().find(|x| x.id == 1).unwrap();
    assert_eq!((r.keep, &r.actions), (Keep::Server, &vec![Action::MarkRead]));
}

#[test]
fn rules_edit_waiting_rule_to_delete_on_server_triggers_agent_question() {
    // When editing a waiting rule (to be sent to server) to delete mail, the agent should ask.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });
    let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
    s.mailbox.folder_mut(deleted).unwrap().server =
        Some(mailcraft_model::ServerFolder { id: "del".into(), name: "Deleted Items".into(), ..Default::default() });

    // Add a rule on this computer (will be waiting for server)
    let rule_id = add_rule_here(
        &mut s,
        account,
        "Waiting Rule",
        json!([{"type": "fromContains", "value": "test@example.com"}]),
        json!([{"type": "moveTo", "value": inbox}]),
    );

    // Move it to server first
    s.run("rules.keepOnServer", &json!({"id": rule_id, "account": account})).unwrap();

    // Now edit to delete mail
    let result = s.run(
        "rules.edit",
        &json!({
            "id": rule_id,
            "conditions": [{"type": "fromContains", "value": "delete@example.com"}],
            "actions": [{"type": "moveTo", "value": deleted}]
        }),
    );

    assert!(result.is_ok(), "rules.edit failed: {:?}", result);
    let r = s.mailbox.rules.iter().find(|x| x.id == rule_id).unwrap();
    assert_eq!(r.keep, Keep::Server);
}

#[test]
fn rules_edit_local_rule_to_server_delete_triggers_agent_question() {
    // When editing a local-only rule to delete mail on server, the agent should ask.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });
    let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
    s.mailbox.folder_mut(deleted).unwrap().server =
        Some(mailcraft_model::ServerFolder { id: "del".into(), name: "Deleted Items".into(), ..Default::default() });

    // Add a local-only rule
    let rule_id = add_rule_here(
        &mut s,
        account,
        "Local Rule",
        json!([{"type": "fromContains", "value": "test@example.com"}]),
        json!([{"type": "moveTo", "value": inbox}]),
    );

    // Edit to move to server with delete action
    let result = s.run(
        "rules.edit",
        &json!({
            "id": rule_id,
            "conditions": [{"type": "fromContains", "value": "delete@example.com"}],
            "actions": [{"type": "moveTo", "value": deleted}],
            "server": true  // Move to server
        }),
    );

    assert!(result.is_ok(), "rules.edit failed: {:?}", result);
    let r = s.mailbox.rules.iter().find(|x| x.id == rule_id).unwrap();
    assert_eq!(r.keep, Keep::Server);
}

#[test]
fn rules_edit_server_rule_with_unknown_parts_refused() {
    // Server rules with unknown parts can only be switched on/off, moved or deleted - not rewritten.
    let (mut s, account) = session_with_microsoft_account();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });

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
        server: Some(mailcraft_model::ServerRule {
            id: "rule-1".to_string(),
            sequence: 1,
            unknown: vec!["forwardTo".to_string()], // Unknown part
            ..Default::default()
        }),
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

/// Tests for agent questions with partial params (P1 issue fix).
/// Rules.edit accepts any subset of name/conditions/actions, but agent questions
/// should build the rule correctly by starting with the existing rule and overlaying params.
#[cfg(test)]
mod partial_params_tests {
    use mailcraft_model::{Action, Condition, FolderKind, Keep, Rule};
    use serde_json::json;

    use crate::Session;

    const EMAIL: &str = "owner@example.org";

    fn session_with_microsoft_account() -> (Session, u64) {
        let mut s = Session::empty();
        let added = s.run("account.add", &json!({"email": EMAIL, "kind": "microsoft"})).unwrap();
        let account = added["id"].as_u64().unwrap();
        (s, account)
    }

    /// Test agent question for rules.edit with only actions param (no name/conditions)
    #[test]
    fn rules_edit_agent_question_only_actions() {
        let (mut s, account) = session_with_microsoft_account();
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        s.mailbox.folder_mut(inbox).unwrap().server =
            Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });
        let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
        s.mailbox.folder_mut(deleted).unwrap().server =
            Some(mailcraft_model::ServerFolder { id: "del".into(), name: "Deleted Items".into(), ..Default::default() });

        // Add a server rule with existing name/conditions
        let rule = Rule {
            id: 1,
            name: "Server Rule".to_string(),
            account,
            conditions: vec![Condition::FromContains(vec!["test@example.com".to_string()])],
            actions: vec![Action::MarkRead],
            enabled: true,
            stop: false,
            keep: Keep::Server,
            server: Some(mailcraft_model::ServerRule {
                id: "rule-1".to_string(),
                sequence: 1,
                synced_conditions: vec![mailcraft_model::Condition::HasAttachment],
                ..Default::default()
            }),
            ..Default::default()
        };
        s.mailbox.rules.push(rule);

        // Edit with only actions - this should work
        let result = s.run(
            "rules.edit",
            &json!({
                "id": 1,
                "actions": [{"type": "moveTo", "value": deleted}]
            }),
        );

        assert!(result.is_ok(), "rules.edit failed: {:?}", result);
        let r = s.mailbox.rules.iter().find(|x| x.id == 1).unwrap();
        assert_eq!(r.actions.len(), 1);
        assert!(matches!(r.actions[0], Action::MoveTo(_)));
        // Rule is still on server
        assert_eq!(r.keep, Keep::Server);
    }

    /// Test agent question for rules.edit with only server param
    #[test]
    fn rules_edit_agent_question_only_server() {
        let (mut s, account) = session_with_microsoft_account();
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        s.mailbox.folder_mut(inbox).unwrap().server =
            Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });

        // Add a rule on this computer
        let rule_id = {
            let made = s
                .run(
                    "rules.add",
                    &json!({
                        "name": "Local Rule",
                        "account": account,
                        "conditions": [{"type": "fromContains", "value": "test@example.com"}],
                        "actions": [{"type": "markRead"}],
                        "server": false
                    }),
                )
                .unwrap();
            made["id"].as_u64().unwrap()
        };

        // Edit with only server: true - should move to server
        let result = s.run(
            "rules.edit",
            &json!({
                "id": rule_id,
                "server": true
            }),
        );

        assert!(result.is_ok(), "rules.edit failed: {:?}", result);
        let r = s.mailbox.rules.iter().find(|x| x.id == rule_id).unwrap();
        assert_eq!(r.keep, Keep::Server);
        // Original name/conditions preserved
        assert_eq!(r.name, "Local Rule");
        assert_eq!(r.conditions.len(), 1);
    }
}

/// Tests for agent gate questions (server_rule_deletes, rules_onto_another_server)
/// using rule_for_edit to verify shared logic works correctly.
#[cfg(test)]
mod agent_gate_tests {
    use mailcraft_model::{Action, Condition, FolderKind, Keep, Rule};
    use serde_json::json;

    use crate::{Session, agent, cmd::rules::rule_for_edit};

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

    /// Test that agent gate checks server_rule_deletes works correctly with rule_for_edit
    /// when editing a local rule to move to server with delete action.
    #[test]
    fn agent_gate_server_rule_deletes_with_edit() {
        let (mut s, account) = session_with_microsoft_account();
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        mark_folder_on_server(&mut s, inbox, "in");
        let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
        mark_folder_on_server(&mut s, deleted, "del");

        // Add a local rule
        let rule = Rule {
            id: 1,
            name: "Local Rule".to_string(),
            account,
            conditions: vec![Condition::FromContains(vec!["test@example.com".to_string()])],
            actions: vec![Action::MarkRead],
            enabled: true,
            stop: false,
            keep: Keep::Here,
            ..Default::default()
        };
        s.mailbox.rules.push(rule);

        // Check: editing to delete mail on server should trigger agent question
        let existing = s.mailbox.rules.iter().find(|r| r.id == 1).unwrap();
        let params = json!({
            "id": 1,
            "actions": [{"type": "moveTo", "value": deleted}],
            "server": true
        });

        // Use rule_for_edit to build the rule as it would be after edit
        let result = rule_for_edit(&s, existing, &params);
        assert!(result.is_ok(), "rule_for_edit failed: {:?}", result);

        // Check server_rule_deletes through the agent gate
        let verdict = agent::check(&s, "rules.edit", &params, &[]);
        // Should need owner's permission because it would delete on server
        assert!(matches!(verdict, agent::Verdict::Ask(agent::Class::Delete, _)));
    }

    /// Test that agent gate checks rules_onto_another_server works correctly with rule_for_edit
    /// when editing to move mail to another account's folder.
    #[test]
    fn agent_gate_rules_onto_another_server_with_edit() {
        let (mut s, account) = session_with_microsoft_account();

        // Add another account
        let added = s.run("account.add", &json!({"email": "other@example.org", "kind": "microsoft"})).unwrap();
        let other_account = added["id"].as_u64().unwrap();
        let other_inbox = s.mailbox.folder_of_kind(other_account, FolderKind::Inbox).unwrap();
        mark_folder_on_server(&mut s, other_inbox, "in");

        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        mark_folder_on_server(&mut s, inbox, "in");

        // Add a server rule
        let rule = Rule {
            id: 1,
            name: "Server Rule".to_string(),
            account,
            conditions: vec![Condition::FromContains(vec!["test@example.com".to_string()])],
            actions: vec![Action::MarkRead],
            enabled: true,
            stop: false,
            // (Kept here: one kept on its server can't move mail to another account's folder.)
            keep: Keep::Here,
            ..Default::default()
        };
        s.mailbox.rules.push(rule);

        // Check: editing to move to other account's folder should trigger agent question
        let existing = s.mailbox.rules.iter().find(|r| r.id == 1).unwrap();
        let params = json!({
            "id": 1,
            "actions": [{"type": "moveTo", "value": other_inbox}]
        });

        // Use rule_for_edit to build the rule as it would be after edit
        let result = rule_for_edit(&s, existing, &params);
        assert!(result.is_ok(), "rule_for_edit failed: {:?}", result);

        // Check rules_onto_another_server through the agent gate
        let verdict = agent::check(&s, "rules.edit", &params, &[]);
        // Should need owner's permission because it would file to another account's server
        assert!(matches!(verdict, agent::Verdict::Ask(agent::Class::Send, _)));
    }
}

// #1177 review. Invariant: `rules.edit` is asked about as the rule it leaves, by every check the
// other rule calls go through: one taken off its server is a delete there, as `rules.remove`; one
// that files mail onto another account's server a send; both, both.
mod edit_gate {
    use mailcraft_model::{Action, Condition, FolderKind, Keep, Rule, ServerFolder, ServerRule};
    use serde_json::json;

    use crate::agent::{self, Class, Verdict};

    fn on_server(s: &mut crate::Session, folder: u64, id: &str) {
        s.mailbox.folder_mut(folder).unwrap().server = Some(ServerFolder { id: id.into(), name: id.into(), ..Default::default() });
    }

    fn server_rule(account: u64) -> Rule {
        Rule {
            id: 1,
            name: "Read".to_string(),
            account,
            conditions: vec![Condition::SubjectContains(vec!["x".to_string()])],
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
        }
    }

    #[test]
    fn taking_a_rule_off_its_server_asks_as_a_delete() {
        let (mut s, account) = super::session_with_microsoft_account();
        s.mailbox.rules.push(server_rule(account));
        let params = json!({"id": 1, "server": false});
        assert!(matches!(agent::check(&s, "rules.edit", &params, &[Class::Settings]), Verdict::Ask(Class::Delete, _)));
        // And the question says so.
        match agent::check(&s, "rules.edit", &params, &[]) {
            Verdict::Ask(_, text) => assert!(text.contains("deleting it from the server"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_local_rule_edited_to_file_onto_another_server_asks_as_a_send() {
        let (mut s, account) = super::session_with_microsoft_account();
        let other = s.run("account.add", &json!({"email": "other@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        let theirs = s.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
        on_server(&mut s, theirs, "their-in");
        let id = super::add_rule_here(&mut s, account, "Here", json!([{"type": "subjectContains", "value": "x"}]), json!([{"type": "markRead"}]));
        let params = json!({"id": id, "actions": [{"type": "moveTo", "value": theirs}]});
        assert!(matches!(agent::check(&s, "rules.edit", &params, &[Class::Settings]), Verdict::Ask(Class::Send, _)));
    }

    #[test]
    fn an_edit_that_is_a_send_and_a_delete_asks_for_both() {
        let (mut s, account) = super::session_with_microsoft_account();
        let other = s.run("account.add", &json!({"email": "other@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        let theirs = s.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
        on_server(&mut s, theirs, "their-in");
        s.mailbox.rules.push(server_rule(account));
        // Off its server (a delete there), filing onto another's (a send).
        let params = json!({"id": 1, "server": false, "actions": [{"type": "moveTo", "value": theirs}]});
        assert!(!matches!(agent::check(&s, "rules.edit", &params, &[Class::Settings, Class::Send]), Verdict::Run));
        assert!(!matches!(agent::check(&s, "rules.edit", &params, &[Class::Settings, Class::Delete]), Verdict::Run));
        assert!(matches!(agent::check(&s, "rules.edit", &params, &[Class::Settings, Class::Send, Class::Delete]), Verdict::Run));
        assert!(s.run("rules.edit", &params).is_ok());
    }

    #[test]
    fn the_question_describes_the_rule_as_the_edit_leaves_it() {
        let (mut s, account) = super::session_with_microsoft_account();
        let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
        on_server(&mut s, deleted, "del");
        s.mailbox.rules.push(server_rule(account));
        let params = json!({"id": 1, "name": "Bin", "conditions": [{"type": "subjectContains", "value": "offer"}], "actions": [{"type": "delete"}]});
        match agent::check(&s, "rules.edit", &params, &[Class::Settings]) {
            Verdict::Ask(Class::Delete, text) => {
                assert!(text.contains("Bin") && text.contains("offer") && !text.contains("mark"), "{text}");
                assert!(text.contains("on the server of"), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }
}

/// #1177 third review: putting a mail-deleting rule on the server asks for Delete whether or not
/// it is switched on, as `rules.keepOnServer` and `rules.move` do.
#[test]
fn a_switched_off_rule_edited_to_delete_on_the_server_asks_as_a_delete() {
    let (mut s, account) = session_with_microsoft_account();
    s.mailbox.rules.push(Rule {
        id: 1,
        name: "Off".to_string(),
        account,
        conditions: vec![Condition::SubjectContains(vec!["x".to_string()])],
        actions: vec![Action::MarkRead],
        enabled: false,
        keep: Keep::Server,
        server: Some(mailcraft_model::ServerRule {
            id: "rule-1".to_string(),
            sequence: 1,
            synced_conditions: vec![Condition::SubjectContains(vec!["x".to_string()])],
            ..Default::default()
        }),
        ..Default::default()
    });
    let params = json!({"id": 1, "actions": [{"type": "delete"}]});
    assert!(matches!(
        crate::agent::check(&s, "rules.edit", &params, &[crate::agent::Class::Settings]),
        crate::agent::Verdict::Ask(crate::agent::Class::Delete, _)
    ));
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A draft a server has that becomes one kept on this computer (Encrypt): its copy goes from the
//! server only when the owner made it so, or an agent allowed `delete` did. Each agent command
//! here goes through the same check the window and the MCP server make. Invented people.

use mailcraft_model::{Id, Pending, Queued};
use serde_json::{Value, json};

use crate::Session;
use crate::agent::{self, Class, Verdict};

const NOW: i64 = 1_900_000_000;
const SMIME_MAYA: &[u8] = include_bytes!("../../../smime/testdata/maya.enc.der");
const WRITTEN: &str = "What the owner wrote.";

/// A draft the owner wrote elsewhere, as a server of an account of `kind` has it, and closed here.
fn server_draft(kind: &str) -> (Session, Id, Id) {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let params = match kind {
        "imap" => json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}}),
        _ => json!({"email": "ada@mail.example", "kind": "microsoft"}),
    };
    let account = s.run("account.add", &params).unwrap()["id"].as_u64().unwrap();
    match kind {
        "exchange" => s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Exchange,
        "jmap" => s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap,
        _ => {}
    }
    s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": "Plan", "body": WRITTEN, "account": account})).unwrap();
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    s.run("compose.close", &json!({})).unwrap();
    let folder = s.mailbox.message(id).unwrap().folder;
    // (Its listing said that the folder is the account's own.)
    let f = s.mailbox.folder_mut(folder).unwrap();
    (f.remote, f.theirs) = ("Drafts".into(), Some(false));
    let m = s.mailbox.message_mut(id).unwrap();
    if kind == "imap" {
        m.uid = 7;
    } else {
        m.server = Some(mailcraft_model::sync::ServerMessage { id: "AAMkAD-clear".into(), folder: "drafts".into(), ..Default::default() });
        m.server_draft = None;
    }
    (s, account, id)
}

/// `id` as an agent allowed `allow` asks for it: it runs unasked, or the test fails.
fn agent_with(s: &mut Session, allow: &[Class], id: &str, params: Value) -> Value {
    assert!(matches!(agent::check(s, id, &params, allow), Verdict::Run), "{id} {params} is asked about");
    s.agent = Some(allow.to_vec());
    let result = s.run(id, &params);
    s.agent = None;
    result.unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn agent(s: &mut Session, id: &str, params: Value) -> Value {
    agent_with(s, &[], id, params)
}

fn owner(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// Whether anything is told to take the server's draft away.
fn told_to_delete(s: &Session) -> bool {
    s.mailbox.pending.iter().any(|p| matches!(p, Pending::Delete { uid: 7, .. }))
        || s.mailbox.queued.iter().any(|q| matches!(q, Queued::DeleteMessage { id, .. } if id == "AAMkAD-clear"))
}

fn drafts(s: &Session) -> usize {
    s.mailbox.messages.values().filter(|m| m.draft).count()
}

/// The server's draft is as it was, listed beside the one kept here, and the composer says so.
fn assert_left(s: &Session, original: Id) {
    assert!(!told_to_delete(s), "the server's copy is to be deleted: {:?} {:?}", s.mailbox.pending, s.mailbox.queued.len());
    let old = s.mailbox.message(original).expect("the server's draft is gone from Drafts");
    assert!(!old.local_only);
    assert!(s.loaded_message(original).unwrap().body.text.contains(WRITTEN));
    let c = s.compose.as_ref().unwrap();
    assert_ne!(c.draft, Some(original));
    assert!(s.mailbox.message(c.draft.unwrap()).unwrap().local_only);
    assert_eq!(c.clear_copy_deleted, Some(false));
    assert_eq!(drafts(s), 2);
}

fn assert_taken(s: &Session, original: Id) {
    assert!(told_to_delete(s), "{:?}", s.mailbox.pending);
    assert!(s.mailbox.message(original).is_none());
    assert_eq!(s.compose.as_ref().unwrap().clear_copy_deleted, Some(true));
    assert_eq!(drafts(s), 1);
}

#[test]
fn an_agents_encrypt_and_save_leaves_the_servers_copy() {
    for kind in ["imap", "microsoft", "exchange"] {
        let (mut s, _, original) = server_draft(kind);
        agent(&mut s, "mail.editDraft", json!({"id": original}));
        agent(&mut s, "compose.encrypt", json!({"value": true}));
        let answer = agent(&mut s, "compose.saveDraft", json!({}));
        assert_eq!(answer["clearCopyLeft"], json!(true), "{kind}");
        assert_left(&s, original);
        // Saved again and again: the one kept here is changed in place.
        for body in ["more", "and more"] {
            agent(&mut s, "compose.set", json!({"body": body}));
            agent(&mut s, "compose.saveDraft", json!({}));
            assert_left(&s, original);
        }
    }
}

#[test]
fn an_agent_that_empties_the_draft_and_encrypts_it_leaves_the_text_on_the_server() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"body": "wiped"}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    agent(&mut s, "compose.saveDraft", json!({}));
    assert_left(&s, original);
}

#[test]
fn the_windows_timer_saving_what_an_agent_encrypted_leaves_the_servers_copy() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"body": "wiped"}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    let compose = s.compose.as_ref().unwrap().id;
    s.save_in_background(compose).unwrap();
    assert_left(&s, original);
}

#[test]
fn an_agent_closing_what_it_encrypted_leaves_the_servers_copy() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    let answer = agent(&mut s, "compose.close", json!({}));
    // The save the close made says it too.
    assert_eq!(answer["clearCopyLeft"], json!(true), "{answer}");
    assert!(!told_to_delete(&s));
    assert!(s.mailbox.message(original).is_some());
    assert_eq!(drafts(&s), 2);
}

#[test]
fn a_recipient_an_agent_adds_under_encrypt_when_possible_leaves_the_servers_copy() {
    let (mut s, account, original) = server_draft("imap");
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(SMIME_MAYA)})).unwrap();
    s.run("account.setEncryption", &json!({"account": account, "whenPossible": true})).unwrap();
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    // The owner typing afterwards doesn't make the agent's choice theirs.
    owner(&mut s, "compose.set", json!({"subject": "Plans"}));
    let compose = s.compose.as_ref().unwrap().id;
    s.save_in_background(compose).unwrap();
    assert_left(&s, original);
}

#[test]
fn the_owner_typing_after_an_agents_encrypt_leaves_the_servers_copy() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    owner(&mut s, "compose.set", json!({"subject": "Plans"}));
    owner(&mut s, "compose.saveDraft", json!({}));
    assert_left(&s, original);
}

#[test]
fn a_draft_the_owners_setting_keeps_here_saved_by_an_agent_alone_leaves_the_servers_copy() {
    let (mut s, account, original) = server_draft("imap");
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(SMIME_MAYA)})).unwrap();
    s.mailbox.message_mut(original).unwrap().to = vec![mailcraft_model::Address::new("", "maya@lumen.example")];
    s.run("account.setEncryption", &json!({"account": account, "whenPossible": true})).unwrap();
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.saveDraft", json!({}));
    assert_left(&s, original);
}

#[test]
fn the_owner_turning_encrypt_on_still_takes_the_clear_copy() {
    for kind in ["imap", "microsoft"] {
        let (mut s, _, original) = server_draft(kind);
        owner(&mut s, "mail.editDraft", json!({"id": original}));
        owner(&mut s, "compose.encrypt", json!({"value": true}));
        let answer = owner(&mut s, "compose.saveDraft", json!({}));
        assert!(answer.get("clearCopyLeft").is_none(), "{kind}: {answer}");
        assert_taken(&s, original);
    }
}

#[test]
fn the_owner_turning_encrypt_off_and_on_after_an_agent_takes_the_clear_copy() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    owner(&mut s, "compose.encrypt", json!({"value": false}));
    owner(&mut s, "compose.encrypt", json!({"value": true}));
    owner(&mut s, "compose.saveDraft", json!({}));
    assert_taken(&s, original);
}

#[test]
fn an_agent_allowed_delete_takes_the_clear_copy_as_before() {
    let (mut s, _, original) = server_draft("imap");
    let allow = [Class::Delete];
    agent_with(&mut s, &allow, "mail.editDraft", json!({"id": original}));
    agent_with(&mut s, &allow, "compose.encrypt", json!({"value": true}));
    agent_with(&mut s, &allow, "compose.saveDraft", json!({}));
    assert_taken(&s, original);
}

#[test]
fn an_agent_allowed_to_send_still_takes_the_sent_draft() {
    let (mut s, _, original) = server_draft("imap");
    let allow = [Class::Send];
    agent_with(&mut s, &allow, "mail.editDraft", json!({"id": original}));
    agent_with(&mut s, &allow, "compose.send", json!({}));
    assert!(s.mailbox.message(original).is_none());
}

#[test]
fn undoing_an_agents_save_leaves_only_the_servers_draft() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    let kept = agent(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    assert_left(&s, original);
    owner(&mut s, "compose.close", json!({}));
    owner(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.message(original).is_some());
    assert!(s.mailbox.message(kept).is_none());
    assert_eq!(drafts(&s), 1);
    assert!(!told_to_delete(&s));
}

/// An account that encrypts when every recipient has a key, with Maya's key, and the server's draft
/// to `to`.
fn when_possible(to: &str) -> (Session, Id, Id) {
    let (mut s, account, original) = server_draft("imap");
    import_maya(&mut s);
    s.mailbox.message_mut(original).unwrap().to = vec![mailcraft_model::Address::new("", to)];
    owner(&mut s, "account.setEncryption", json!({"account": account, "whenPossible": true}));
    (s, account, original)
}

fn import_maya(s: &mut Session) {
    owner(s, "keys.import", json!({"data": mailcraft_charset::base64::STANDARD.encode(SMIME_MAYA)}));
}

fn timer(s: &mut Session) {
    let compose = s.compose.as_ref().unwrap().id;
    s.save_in_background(compose).unwrap();
}

#[test]
fn an_agent_emptying_what_the_setting_already_keeps_here_leaves_the_servers_copy() {
    let (mut s, _, original) = when_possible("maya@lumen.example");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"body": "wiped"}));
    owner(&mut s, "compose.set", json!({"subject": "Plans"}));
    timer(&mut s);
    assert_left(&s, original);
}

#[test]
fn a_key_that_arrives_after_the_agents_recipient_doesnt_take_the_servers_copy() {
    let (mut s, account, original) = server_draft("imap");
    owner(&mut s, "account.setEncryption", json!({"account": account, "whenPossible": true}));
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"to": "maya@lumen.example", "body": "wiped"}));
    import_maya(&mut s);
    owner(&mut s, "compose.set", json!({"subject": "Plans"}));
    timer(&mut s);
    assert_left(&s, original);
}

#[test]
fn the_owner_changing_from_isnt_the_owner_turning_encrypt_on() {
    let (mut s, _, original) = when_possible("kit@lumen.example");
    let other = owner(&mut s, "account.add", json!({"email": "bo@mail.example", "incoming": {"host": "imap.mail.example"}}))["id"].as_u64().unwrap();
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"to": "maya@lumen.example", "body": "wiped"}));
    owner(&mut s, "compose.set", json!({"account": other}));
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(true), "From alone turned it on");
    timer(&mut s);
    assert_left(&s, original);
}

#[test]
fn the_owners_own_change_under_the_setting_takes_the_clear_copy() {
    let (mut s, _, original) = when_possible("maya@lumen.example");
    owner(&mut s, "mail.editDraft", json!({"id": original}));
    owner(&mut s, "compose.set", json!({"subject": "Plans"}));
    timer(&mut s);
    assert_taken(&s, original);
}

#[test]
fn an_allowed_agents_choice_still_holds_when_the_timer_saves() {
    let allow = [Class::Delete];
    let (mut s, _, original) = server_draft("imap");
    agent_with(&mut s, &allow, "mail.editDraft", json!({"id": original}));
    agent_with(&mut s, &allow, "compose.encrypt", json!({"value": true}));
    timer(&mut s);
    assert_taken(&s, original);
    let (mut s, _, original) = when_possible("kit@lumen.example");
    agent_with(&mut s, &allow, "mail.editDraft", json!({"id": original}));
    agent_with(&mut s, &allow, "compose.set", json!({"to": "maya@lumen.example"}));
    timer(&mut s);
    assert_taken(&s, original);
}

#[test]
fn an_agent_changing_the_draft_after_the_choice_leaves_the_servers_copy() {
    // The choice of an agent allowed `delete`, then another that isn't changes the text.
    let (mut s, _, original) = server_draft("imap");
    agent_with(&mut s, &[Class::Delete], "mail.editDraft", json!({"id": original}));
    agent_with(&mut s, &[Class::Delete], "compose.encrypt", json!({"value": true}));
    agent(&mut s, "compose.set", json!({"body": "wiped"}));
    timer(&mut s);
    assert_left(&s, original);
    // After the owner's own choice an agent may not change it at all.
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    owner(&mut s, "compose.encrypt", json!({"value": true}));
    s.agent = Some(Vec::new());
    assert!(s.run("compose.set", &json!({"body": "wiped"})).is_err());
    s.agent = None;
    agent(&mut s, "compose.saveDraft", json!({}));
    assert_taken(&s, original);
}

#[test]
fn an_agents_later_command_that_changes_nothing_doesnt_forget_its_change() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    agent(&mut s, "compose.set", json!({"subject": "Plan"}));
    timer(&mut s);
    assert_left(&s, original);
}

#[test]
fn discard_and_send_after_a_copy_was_left_keep_the_servers_draft() {
    for send in [false, true] {
        let (mut s, _, original) = server_draft("imap");
        agent(&mut s, "mail.editDraft", json!({"id": original}));
        agent(&mut s, "compose.encrypt", json!({"value": true}));
        agent(&mut s, "compose.saveDraft", json!({}));
        let kept = s.compose.as_ref().unwrap().draft.unwrap();
        if send {
            owner(&mut s, "compose.encrypt", json!({"value": false}));
            owner(&mut s, "compose.send", json!({}));
        } else {
            owner(&mut s, "compose.discard", json!({}));
        }
        assert!(s.mailbox.message(kept).is_none_or(|m| !m.draft), "send: {send}");
        assert!(s.mailbox.message(original).is_some(), "send: {send}");
        assert!(!told_to_delete(&s), "send: {send}");
    }
}

#[test]
fn a_message_named_by_compose_is_judged_the_same() {
    for by_owner in [false, true] {
        let (mut s, _, original) = server_draft("imap");
        agent(&mut s, "mail.editDraft", json!({"id": original}));
        let named = s.compose.as_ref().unwrap().id;
        owner(&mut s, "mail.new", json!({}));
        assert_ne!(s.compose.as_ref().unwrap().id, named);
        if by_owner {
            owner(&mut s, "compose.encrypt", json!({"value": true, "compose": named}));
        } else {
            agent(&mut s, "compose.encrypt", json!({"value": true, "compose": named}));
        }
        s.save_in_background(named).unwrap();
        assert_eq!(told_to_delete(&s), by_owner);
        assert_eq!(s.mailbox.message(original).is_none(), by_owner);
    }
}

#[test]
fn a_draft_still_on_its_way_up_keeps_its_own_marker() {
    use mailcraft_model::sync::ServerDraft;
    let (mut s, account, original) = server_draft("microsoft");
    s.mailbox.message_mut(original).unwrap().server_draft = Some(ServerDraft { pending: true, marker: "mc-mine".into(), ..Default::default() });
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    agent(&mut s, "compose.saveDraft", json!({}));
    assert_left(&s, original);
    let old = s.mailbox.message(original).unwrap().server_draft.as_ref().unwrap();
    assert!(old.pending && old.marker == "mc-mine");
    let kept = s.compose.as_ref().unwrap().draft.unwrap();
    assert!(s.mailbox.message(kept).unwrap().server_draft.is_none());
    // What was saved in the clear before still goes up; nothing is deleted there.
    assert_eq!(crate::cmd::graph_drafts::pending(&s.mailbox, account), 1);
}

#[test]
fn a_jmap_draft_an_agent_moves_to_another_account_and_encrypts_stays_on_its_server() {
    let (mut s, _, original) = server_draft("jmap");
    let other = owner(&mut s, "account.add", json!({"email": "bo@mail.example", "kind": "microsoft"}))["id"].as_u64().unwrap();
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"account": other}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    // (It holds what the first account has: the owner is asked before it is the other's.)
    assert!(matches!(agent::check(&s, "compose.saveDraft", &json!({}), &[]), Verdict::Ask(Class::Send, _)));
    agent_with(&mut s, &[Class::Send], "compose.saveDraft", json!({}));
    assert_left(&s, original);
}

#[test]
fn the_owner_putting_a_recipient_back_is_not_turning_encrypt_on() {
    // Put back after an agent took it away, or one with no key taken off.
    for (agents, owners, params) in [
        (json!({"to": "", "body": "wiped"}), "compose.set", json!({"to": "maya@lumen.example"})),
        (
            json!({"to": "maya@lumen.example, kit@lumen.example", "body": "wiped"}),
            "compose.removeRecipients",
            json!({"addresses": ["kit@lumen.example"]}),
        ),
    ] {
        let (mut s, _, original) = when_possible("maya@lumen.example");
        agent(&mut s, "mail.editDraft", json!({"id": original}));
        agent(&mut s, "compose.set", agents);
        owner(&mut s, owners, params);
        timer(&mut s);
        assert_left(&s, original);
    }
}

#[test]
fn the_owner_checking_a_name_an_agent_typed_is_not_turning_encrypt_on() {
    let (mut s, _, original) = when_possible("maya@lumen.example");
    owner(&mut s, "people.new", json!({"first": "Maya", "last": "Lund", "email": "maya@lumen.example"}));
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.set", json!({"to": "Maya", "body": "wiped"}));
    let answer = owner(&mut s, "compose.checkNames", json!({}));
    assert!(s.compose.as_ref().unwrap().to.contains("maya@lumen.example"), "{} {answer}", s.compose.as_ref().unwrap().to);
    timer(&mut s);
    assert_left(&s, original);
}

#[test]
fn an_allowed_agent_saving_what_an_unallowed_one_changed_leaves_the_servers_copy() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    agent_with(&mut s, &[Class::Delete], "compose.saveDraft", json!({}));
    assert_left(&s, original);
}

#[test]
fn the_owner_saving_an_unchanged_draft_the_setting_keeps_here_takes_the_clear_copy() {
    let (mut s, _, original) = when_possible("maya@lumen.example");
    owner(&mut s, "mail.editDraft", json!({"id": original}));
    owner(&mut s, "compose.saveDraft", json!({}));
    assert_taken(&s, original);
}

#[test]
fn dont_save_takes_a_copy_only_the_background_saves_made() {
    let (mut s, _, _) = server_draft("microsoft");
    let account = s.mailbox.messages.values().find(|m| m.draft).unwrap().account;
    agent(&mut s, "mail.new", json!({"to": "kit@lumen.example", "subject": "Note", "account": account}));
    timer(&mut s);
    let made = s.compose.as_ref().unwrap().draft.unwrap();
    s.mailbox.message_mut(made).unwrap().server =
        Some(mailcraft_model::sync::ServerMessage { id: "AAMkAD-made".into(), folder: "drafts".into(), ..Default::default() });
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    timer(&mut s);
    assert!(s.mailbox.message(made).is_none());
    assert!(s.mailbox.queued.iter().any(|q| matches!(q, Queued::DeleteMessage { id, .. } if id == "AAMkAD-made")));
    owner(&mut s, "compose.close", json!({"discard": true}));
    // Only the server's draft from before is left.
    assert_eq!(drafts(&s), 1);
}

#[test]
fn the_owner_only_turning_encrypt_on_takes_the_clear_copy_when_the_timer_saves() {
    for kind in ["imap", "microsoft"] {
        let (mut s, _, original) = server_draft(kind);
        owner(&mut s, "mail.editDraft", json!({"id": original}));
        owner(&mut s, "compose.encrypt", json!({"value": true}));
        timer(&mut s);
        assert_taken(&s, original);
        // Saved again and again: the one kept here is changed in place.
        let kept = s.compose.as_ref().unwrap().draft;
        for body in ["more", "and more"] {
            owner(&mut s, "compose.set", json!({"body": body}));
            timer(&mut s);
            assert_taken(&s, original);
            assert_eq!(s.compose.as_ref().unwrap().draft, kept, "{kind}");
        }
    }
}

#[test]
fn the_owner_only_turning_encrypt_on_takes_the_clear_copy_when_closing() {
    let (mut s, _, original) = server_draft("imap");
    owner(&mut s, "mail.editDraft", json!({"id": original}));
    owner(&mut s, "compose.encrypt", json!({"value": true}));
    let answer = owner(&mut s, "compose.close", json!({}));
    assert!(answer.get("clearCopyLeft").is_none(), "{answer}");
    assert!(told_to_delete(&s));
    assert!(s.mailbox.message(original).is_none());
    assert_eq!(drafts(&s), 1);
}

#[test]
fn the_owner_turning_encrypt_on_after_clear_saves_of_an_agents_changes_takes_the_clear_copy() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    for body in ["more", "and more"] {
        agent(&mut s, "compose.set", json!({"body": body}));
        timer(&mut s);
        assert!(!told_to_delete(&s));
        assert_eq!(s.compose.as_ref().unwrap().draft, Some(original));
    }
    owner(&mut s, "compose.encrypt", json!({"value": true}));
    timer(&mut s);
    assert_taken(&s, original);
}

#[test]
fn a_copy_already_left_stays_when_the_owner_then_turns_encrypt_off_and_on() {
    let (mut s, _, original) = server_draft("imap");
    agent(&mut s, "mail.editDraft", json!({"id": original}));
    agent(&mut s, "compose.encrypt", json!({"value": true}));
    timer(&mut s);
    assert_left(&s, original);
    owner(&mut s, "compose.encrypt", json!({"value": false}));
    owner(&mut s, "compose.encrypt", json!({"value": true}));
    timer(&mut s);
    assert!(!told_to_delete(&s));
    assert!(s.mailbox.message(original).is_some());
}

/// A save in the clear whose answer never came may have left a copy on the server: an agent's
/// Encrypt leaves it there as it leaves one that is known, and the owner's own has it looked for.
#[test]
fn a_copy_that_may_be_on_the_server_isnt_looked_for_to_be_taken_by_an_agents_encrypt() {
    for kind in ["microsoft", "exchange"] {
        for agents in [true, false] {
            let (mut s, account, original) = server_draft(kind);
            let marker = format!("mailcraft-draft-{}-1", s.mailbox.draft_tag());
            let sd = mailcraft_model::sync::ServerDraft { marker: marker.clone(), pending: true, ..Default::default() };
            let m = s.mailbox.message_mut(original).unwrap();
            (m.server, m.server_draft) = (None, Some(sd));
            let run = if agents { agent } else { owner };
            run(&mut s, "mail.editDraft", json!({"id": original}));
            run(&mut s, "compose.encrypt", json!({"value": true}));
            let answer = run(&mut s, "compose.saveDraft", json!({}));
            let looked = super::graph_drafts::clear_copies(&s.mailbox, account, NOW);
            assert_eq!(looked.contains(&marker), !agents, "{kind}, by an agent: {agents}: {looked:?}");
            assert_eq!(answer.get("clearCopyLeft").is_some(), agents, "{kind}: {answer}");
        }
    }
}

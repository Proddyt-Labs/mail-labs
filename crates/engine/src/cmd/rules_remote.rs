// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The rules of a Microsoft account, kept on its server (#566, Graph's `messageRules`).
//!
//! The engine does no I/O: a host with sockets (`mailcraft_net::graph::rules`) asks what is to
//! be told to the server (`sync.ruleChanges`, [`rule_upload`]), says what the server made of it
//! (`sync.applyRuleChanges`, [`apply_rule_outcomes`]) and brings the server's rules
//! (`sync.applyRules`, [`merge_rules`]).
//!
//! **What a rule remembers.** A rule the server has keeps its id there and, beside whether it is
//! switched on and where it stands, the same two as the server last had them
//! ([`mailcraft_model::ServerRule`]). What was changed here since is the difference, and only that
//! is sent: a rule is never rewritten on the server, so one with parts this version doesn't know
//! stays as it was made. A rule to go to the server and not there yet is sent whole, after those
//! there; one the server refuses stays on this computer, and says why. One the server says it
//! doesn't let be changed is moved all the same: its new place goes first, and if the server won't
//! have it, it and every place of the account's rules not yet sent go back to where the server has
//! them, and that is said.
//!
//! **A lost answer.** A rule whose creation went out and got no answer (the connection dropped,
//! or MailCraft was closed) may be on the server already: it is marked
//! ([`mailcraft_model::Rule::unanswered`], from when its job starts, [`mark_sent`]) and not sent
//! again until the server's rules have been read whole. A rule there with the same name, conditions,
//! exceptions and actions is then taken as it; when there is none, it is sent again. Only such a rule is
//! taken for one of the server's that looks the same: a rule never sent is never taken for one
//! made elsewhere. One deleted here meanwhile is remembered by what it is
//! ([`mailcraft_model::RuleGone::made`]): the next whole read deletes the one there that looks the
//! same, or, finding none, lets it go. An answer that says what became of it ends that, for a rule
//! there that looks the same is then somebody else's. A job sends before it reads, and its answer
//! is taken in in that order, so a whole read that comes with it is later than what it sent.
//!
//! **Conflicts.** A download is the server's word on everything but what was changed here and not
//! sent yet. A rule the server no longer has goes from here too, even one switched or moved here
//! since: a deletion elsewhere wins, and that is said. A rule deleted here is remembered ([`mailcraft_model::RuleGone`])
//! until the server has been told, and is not brought back by a download that still shows it.
//!
//! Everything from outside is hostile: ids and text are cut by [`RemoteRule::tidy`], counts are
//! capped, and a download or an answer for another account is refused whole.

use std::collections::{HashMap, HashSet};

use mailcraft_model::remote_rules::{
    MAX_RULE_OPS, MAX_SERVER_RULES, RemoteRule, RuleOp, RuleOpKind, RuleOutcome, RuleResult, RulesDownload, RulesUpload, RulesUploaded,
};
use mailcraft_model::{Action, Condition, Id, Keep, MAX_RULE_GONE, MAX_RULES, Mailbox, Rule, RuleGone, RulePart, ServerRule, same_conditions};
use serde_json::{Value, json};

use super::remote::{Merged, owner};
use super::rules::server_cannot;
use super::{bad, fail};
use crate::{CmdError, CmdResult, CommandSpec, Session};

const MAX_OUTCOMES: usize = 1_000;
const MAX_SHOWN: usize = 200;
/// What a move to a folder is called among the parts of a server's rule, when it goes to a folder
/// this mailbox doesn't have.
const MOVE_PART: &str = "moveToFolder";
/// And of the folder it copies mail to.
const COPY_PART: &str = "copyToFolder";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("sync.ruleChanges", "Rule Changes to Send", "Send / Receive", rule_changes_command)
            .pure()
            .params(r#"{"account": number} — what that Microsoft account's server is to be told of rules made, switched on or off, moved or deleted here: {"account", "email", "ops": [{"kind": "create"|"update"|"delete", "rule": number, "id"?: string, "enabled"?: bool, "sequence"?: number, "body"?: RemoteRule, "parts"?: ["name"|"conditions"|"exceptions"|"actions"] (of a change: the parts of `body` to send), "locked"?: bool (the move of a rule the server says it doesn't let be changed: it comes first, its refusal is the rule's and not the account's, and stops the rest)}]}"#),
        CommandSpec::new("sync.applyRuleChanges", "Apply Sent Rule Changes", "Send / Receive", apply_rule_changes_command)
            .pure()
            .params(r#"{"result": RulesUploaded} — what a host heard from the server: {"account": number, "email"?: string, "outcomes": [{"kind", "rule": number, "id"?: string, "result": "done"|"gone"|"denied"|"failed"|"refused", "enabled"?: bool, "sequence"?: number, "error"?: string, "body"?: RemoteRule, "parts"?: ["name"|"conditions"|"exceptions"|"actions"] (the op's, given back as they went)}]} — answers {"done", "failed", "messages": [string]}"#),
        CommandSpec::new("sync.applyRules", "Apply Downloaded Rules", "Send / Receive", apply_rules_command)
            .pure()
            .params(r#"{"download": RulesDownload} — what a host brought from the account's server: {"account": number, "email"?: string, "complete": bool, "rules": [{"id", "name", "sequence", "enabled", "readOnly", "error", "conditions", "exceptions", "actions", "moveTo", "copyTo", "stop", "unknown": [string]}]} — answers {"added", "updated", "removed", "unchanged", "skipped", "complete"}"#),
    ]
}

/// The accounts whose rules are kept on their server.
pub fn rule_accounts(mailbox: &Mailbox) -> Vec<Id> {
    mailbox.accounts.iter().map(|a| a.id).filter(|id| mailbox.keeps_rules(*id)).collect()
}

/// How many changes wait to be told to `account`'s server.
pub fn rules_waiting(mailbox: &Mailbox, account: Id) -> usize {
    upload_of(mailbox, account).map_or(0, |ops| ops.len())
}

/// What the server calls the folder with the id `folder`, when it is one of `account`'s.
fn server_folder(mailbox: &Mailbox, account: Id, folder: Id) -> Option<String> {
    let f = mailbox.folder(folder).filter(|f| f.account == account)?;
    f.server.as_ref().map(|s| s.id.clone()).filter(|id| !id.is_empty())
}

/// The rule as it is sent to the server to be made there, and whether its actions are whole: a
/// folder it moves or copies mail to that the server can't be told of is left out (#2430).
fn remote_of(mailbox: &Mailbox, account: Id, rule: &Rule, sequence: i32) -> (RemoteRule, bool) {
    let mut move_to = String::new();
    let mut copy_to = String::new();
    let mut actions = Vec::new();
    let mut whole = true;
    for action in &rule.actions {
        let (to, folder) = match action {
            Action::MoveTo(folder) => (&mut move_to, folder),
            Action::CopyTo(folder) => (&mut copy_to, folder),
            other => {
                actions.push(other.clone());
                continue;
            }
        };
        match server_folder(mailbox, account, *folder) {
            Some(id) => *to = id,
            None => whole = false,
        }
    }
    let remote = RemoteRule {
        id: String::new(),
        name: rule.name.clone(),
        sequence,
        enabled: rule.enabled,
        conditions: rule.conditions.clone(),
        exceptions: rule.exceptions.clone(),
        actions,
        move_to,
        copy_to,
        stop: rule.stop,
        ..Default::default()
    };
    (remote, whole)
}

fn upload_of(mailbox: &Mailbox, account: Id) -> Result<Vec<RuleOp>, CmdError> {
    if !mailbox.keeps_rules(account) {
        return Err(bad("that account doesn't keep its rules on its server"));
    }
    let mut ops: Vec<RuleOp> = Vec::new();
    for gone in mailbox.rule_gone.iter().filter(|gone| gone.account == account && !gone.id.is_empty() && !gone.held) {
        ops.push(RuleOp { kind: RuleOpKind::Delete, id: gone.id.clone(), ..Default::default() });
    }
    let mine = || mailbox.rules.iter().filter(move |r| r.account == account);
    // (What came with a mailbox file waits for the owner's say-so.)
    let held = |r: &Rule| mailbox.from_file.rules.contains(&r.id);
    // A rule the server doesn't let be changed, moved here, is told its place first, and alone
    // (it is never switched here): the server may not have it, and then the places of the others
    // aren't sent, and go back with it (#566).
    let (locked, free): (Vec<&Rule>, Vec<&Rule>) = mine().filter(|r| r.changed_here() && !held(r)).partition(|r| r.read_only());
    for rule in locked.into_iter().chain(free) {
        let Some(server) = rule.server.as_ref() else { continue };
        let locked = rule.read_only();
        // The parts changed here, and only they (one with parts not known here is never rewritten,
        // only switched and moved): what was changed elsewhere and not read yet stays as it is
        // there. A rule the server doesn't let be changed is told its place alone.
        let mut parts = if locked { Vec::new() } else { rule.changed_parts() };
        let (remote, whole) = remote_of(mailbox, account, rule, server.sequence);
        // Actions without a move or copy the server has would take it off there: they wait.
        if !whole {
            parts.retain(|p| *p != RulePart::Actions);
        }
        let body = (!parts.is_empty()).then_some(remote);
        let enabled = (rule.enabled != server.synced_enabled && !locked).then_some(rule.enabled);
        let sequence = (server.sequence != server.synced_sequence).then_some(server.sequence);
        // (A change that says nothing would be refused at every look, for ever.)
        if body.is_none() && enabled.is_none() && sequence.is_none() {
            continue;
        }
        ops.push(RuleOp { kind: RuleOpKind::Update, rule: rule.id, id: server.id.clone(), enabled, sequence, body, locked, parts });
    }
    // After every rule the server has.
    let last = mine().filter_map(|r| r.server.as_ref()).filter(|s| !s.id.is_empty()).map(|s| s.sequence.max(s.synced_sequence)).max().unwrap_or(0);
    let mut next = last.saturating_add(1);
    for rule in mine().filter(|r| r.waiting() && !r.unanswered && !held(r) && server_cannot(mailbox, r, account).is_none()) {
        let (remote, whole) = remote_of(mailbox, account, rule, next);
        if !whole {
            continue;
        }
        ops.push(RuleOp { kind: RuleOpKind::Create, rule: rule.id, body: Some(remote), ..Default::default() });
        next = next.saturating_add(1);
    }
    ops.truncate(MAX_RULE_OPS);
    Ok(ops)
}

/// Mark the rules whose creation goes out with `upload` (the window calls this as their job
/// starts): until an answer says what became of them, or the server's rules have been read
/// whole, they aren't sent again. Not an undo step.
pub fn mark_sent(s: &mut Session, upload: &RulesUpload) {
    let mut marked = false;
    for op in upload.ops.iter().filter(|op| op.kind == RuleOpKind::Create) {
        if let Some(rule) = s.mailbox.rules.iter_mut().find(|r| r.id == op.rule && r.account == upload.account && r.waiting()) {
            marked |= !rule.unanswered;
            rule.unanswered = true;
        }
    }
    // Going back to a mailbox from before would have a rule made again, or bring a deleted one
    // back here alone, to be taken away again by the next read (#566).
    if marked || upload.ops.iter().any(|op| op.kind == RuleOpKind::Delete) {
        s.forget_history();
    }
    if marked {
        s.mailbox_changed();
    }
}

/// Unmark the rules [`mark_sent`] marked for `upload` that went nowhere: every one when nothing
/// of it went out (the sign-in didn't cover changing the rules, or failed), and else those the
/// job stopped before, of which `told` says nothing (a sign-in refused, a busy server or a lost
/// connection ended it). They go with the next job.
pub fn not_sent(s: &mut Session, upload: &RulesUpload, told: &[RuleOutcome]) {
    let (mut unmarked, mut let_go) = (false, false);
    let reached = |op: &RuleOp| told.iter().any(|o| o.kind == RuleOpKind::Create && o.rule == op.rule);
    for op in upload.ops.iter().filter(|op| op.kind == RuleOpKind::Create && !reached(op)) {
        if let Some(rule) = s.mailbox.rules.iter_mut().find(|r| r.id == op.rule && r.account == upload.account && r.waiting()) {
            unmarked |= rule.unanswered;
            rule.unanswered = false;
        }
        let_go |= forget_made(&mut s.mailbox, upload.account, op.rule);
    }
    // Undone and done again, a rule let go of would be looked for on the server again.
    if let_go {
        s.forget_history();
    }
    if unmarked || let_go {
        s.mailbox_changed();
    }
}

/// What was kept of `rule`, deleted here while the server was making it, is let go of: it is known
/// now what became of it, and a rule there that looks the same is somebody else's. Whether
/// anything was.
fn forget_made(mailbox: &mut Mailbox, account: Id, rule: Id) -> bool {
    let had = mailbox.rule_gone.len();
    mailbox.rule_gone.retain(|g| !(g.account == account && g.made.as_deref().is_some_and(|r| r.id == rule)));
    mailbox.rule_gone.len() != had
}

/// What `account`'s server is to be told.
pub fn rule_upload(mailbox: &Mailbox, account: Id) -> Result<RulesUpload, CmdError> {
    let ops = upload_of(mailbox, account)?;
    let a = mailbox.account(account).ok_or_else(|| fail("no such account"))?;
    Ok(RulesUpload { account, email: a.email.trim().to_string(), ops })
}

/// A server's rule as the mailbox keeps it: its conditions, its actions with the move to a folder
/// of the mailbox, and the parts that aren't known here.
fn local_of(mailbox: &Mailbox, account: Id, remote: &RemoteRule) -> (Vec<Action>, Vec<String>) {
    let mut actions = remote.actions.clone();
    let mut unknown = remote.unknown.clone();
    for (there, part, copy) in [(&remote.copy_to, COPY_PART, true), (&remote.move_to, MOVE_PART, false)] {
        if there.is_empty() {
            continue;
        }
        let folder = mailbox.folders.iter().find(|f| f.account == account && f.server.as_ref().is_some_and(|s| s.id == *there));
        match folder {
            Some(f) => actions.insert(0, if copy { Action::CopyTo(f.id) } else { Action::MoveTo(f.id) }),
            None if !unknown.iter().any(|u| u == part) => unknown.push(part.to_string()),
            None => {}
        }
    }
    (actions, unknown)
}

/// What is said of a rule changed elsewhere, with a part MailCraft doesn't know, while it was
/// changed here.
fn changed_elsewhere(name: &str) -> String {
    format!("The rule \"{name}\" was changed in Outlook or on the web in a way MailCraft can't show, so the change made to it here was let go of")
}

/// What is said of a rule deleted on the server while it was switched or moved here.
fn deleted_elsewhere(name: &str) -> String {
    format!("The rule \"{name}\" was deleted in Outlook or on the web, so it is deleted here too, with the change made to it here")
}

/// A rule made here that went to the server and the server's `remote` (its actions and the parts
/// not known here, as [`local_of`] has them) are the same one, as far as can be told. One with
/// more to it than is known here, or that can't be changed, was made elsewhere.
fn alike(here: &Rule, remote: &RemoteRule, actions: &[Action], unknown: &[String]) -> bool {
    unknown.is_empty()
        && !remote.read_only
        && here.name.eq_ignore_ascii_case(&remote.name)
        && same_conditions(&here.conditions, &remote.conditions)
        && same_conditions(&here.exceptions, &remote.exceptions)
        && same_actions(&here.actions, actions)
        && here.stop == remote.stop
}

/// Whether two rules do the same, whichever way the categories are written. An action said twice
/// counts once: it goes to the server once, which gives it back so.
fn same_actions(here: &[Action], there: &[Action]) -> bool {
    let same = |a: &Action, b: &Action| match (a, b) {
        (Action::Categorize(x), Action::Categorize(y)) => mailcraft_model::sync::same_category(x, y),
        _ => a == b,
    };
    here.iter().all(|a| there.iter().any(|b| same(a, b))) && there.iter().all(|b| here.iter().any(|a| same(a, b)))
}

/// Merge the rules a server has into the mailbox (see the module). Nothing is changed when this
/// returns an error. Doing it twice changes nothing the second time.
pub fn merge_rules(mailbox: &mut Mailbox, download: &RulesDownload) -> Result<Merged, CmdError> {
    let account = owner(mailbox, download.account, &download.email)?.id;
    if !mailbox.keeps_rules(account) {
        return Err(bad("that account doesn't keep its rules on its server"));
    }
    let mut merged = Merged::default();
    let told: HashSet<String> = mailbox.rule_gone.iter().filter(|g| g.account == account && !g.id.is_empty()).map(|g| g.id.clone()).collect();
    let mut known: HashMap<String, Id> = HashMap::new();
    for rule in mailbox.rules.iter().filter(|r| r.account == account && r.on_server()) {
        if let Some(server) = rule.server.as_ref() {
            known.entry(server.id.clone()).or_insert(rule.id);
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    for remote in download.rules.iter().take(MAX_SERVER_RULES) {
        let mut remote = remote.clone();
        remote.tidy();
        if remote.id.is_empty() || !seen.insert(remote.id.clone()) || told.contains(&remote.id) {
            merged.skipped += 1;
            continue;
        }
        let (actions, unknown) = local_of(mailbox, account, &remote);
        let fresh = |sequence: i32| ServerRule {
            id: remote.id.clone(),
            sequence,
            synced_enabled: remote.enabled,
            synced_sequence: remote.sequence,
            synced_name: remote.name.clone(),
            synced_conditions: remote.conditions.clone(),
            synced_exceptions: remote.exceptions.clone(),
            synced_actions: actions.clone(),
            synced_stop: remote.stop,
            unknown: unknown.clone(),
            read_only: remote.read_only,
            error: remote.error,
        };
        let at = known.get(&remote.id).and_then(|id| mailbox.rules.iter().position(|r| r.id == *id));
        if let Some(i) = at {
            let Some(old) = mailbox.rules.get(i) else { continue };
            let mut rule = old.clone();
            let had = old.server.clone().unwrap_or_default();
            // What was changed here and not sent yet stays; the rest is the server's.
            // (A rule of a mailbox file that says nothing of what the server last had is the server's.)
            let unknown_base = mailbox.came_with_file(old.id) && old.synced_empty();
            let enabled = if old.enabled != had.synced_enabled && !unknown_base { old.enabled } else { remote.enabled };
            let sequence = if had.sequence != had.synced_sequence && !unknown_base { had.sequence } else { remote.sequence };
            rule.enabled = enabled;
            rule.server = Some(fresh(sequence));
            // What was changed here and not sent yet (against what the server last had, `had.synced_*`)
            // stays; the rest is the server's, the owner's capitals kept (the server keeps words in
            // capitals). A rule saved before the server's values were kept has no baseline: all of
            // it is the server's.
            // One that has a part not known here now (added in Outlook or on the web) is the
            // server's whole: a change made here couldn't go to it, and is let go of, and said.
            let kept = !had.synced_conditions.is_empty() && unknown.is_empty();
            if !unknown.is_empty() && !old.changed_parts().is_empty() {
                merged.say(changed_elsewhere(&old.name));
            }
            // (A name compares exactly: a rename in capitals alone is one, here or there.)
            let changed_name = kept && rule.name != had.synced_name;
            if !changed_name {
                rule.name.clone_from(&remote.name);
            }
            if !(kept && !same_conditions(&rule.conditions, &had.synced_conditions)) && !same_conditions(&rule.conditions, &remote.conditions) {
                rule.conditions = remote.conditions.clone();
            }
            if !(kept && !same_conditions(&rule.exceptions, &had.synced_exceptions)) && !same_conditions(&rule.exceptions, &remote.exceptions) {
                rule.exceptions = remote.exceptions.clone();
            }
            if !(kept && !same_actions(&rule.actions, &had.synced_actions)) && !same_actions(&rule.actions, &actions) {
                rule.actions = actions.clone();
            }
            if !(kept && rule.stop != had.synced_stop) {
                rule.stop = remote.stop;
            }
            // What the server has is what it said; but where the owner's spelling or order is the
            // same as that, it is the baseline too, so that a download changes nothing here.
            if let Some(server) = rule.server.as_mut() {
                if same_conditions(&rule.conditions, &remote.conditions) {
                    server.synced_conditions = rule.conditions.clone();
                }
                if same_conditions(&rule.exceptions, &remote.exceptions) {
                    server.synced_exceptions = rule.exceptions.clone();
                }
                if same_actions(&rule.actions, &actions) {
                    server.synced_actions = rule.actions.clone();
                }
            }
            rule.keep = Keep::Server;
            rule.refused.clear();
            if rule == *old {
                merged.unchanged += 1;
            } else if let Some(slot) = mailbox.rules.get_mut(i) {
                *slot = rule;
                merged.updated += 1;
            }
            continue;
        }
        // One deleted here while the server was making it, with no answer: the server made it,
        // and is told to delete it.
        let unmade =
            mailbox.rule_gone.iter().position(|g| g.account == account && g.made.as_deref().is_some_and(|r| alike(r, &remote, &actions, &unknown)));
        if let Some(gone) = unmade.and_then(|i| mailbox.rule_gone.get_mut(i)) {
            (gone.id, gone.made) = (remote.id.clone(), None);
            merged.updated += 1;
            continue;
        }
        // A rule made here whose answer was lost (the server made it, the word didn't come) is the
        // same one: taken in, not made twice. Only one that went out without an answer is.
        let twin = mailbox.rules.iter().position(|r| r.account == account && r.waiting() && r.unanswered && alike(r, &remote, &actions, &unknown));
        if let Some(i) = twin
            && let Some(rule) = mailbox.rules.get_mut(i)
        {
            // The server has the rule as it was sent (deduplicated if needed). Keep local enabled
            // since it might have changed since sending. Update name/conditions/actions/stop from
            // server (deduplicated), then set server info.
            let local_enabled = rule.enabled;
            rule.server = Some(fresh(remote.sequence));
            rule.enabled = local_enabled;
            rule.name = remote.name.clone();
            rule.conditions = remote.conditions.clone();
            rule.exceptions = remote.exceptions.clone();
            rule.actions = actions;
            rule.stop = remote.stop;
            rule.unanswered = false;
            merged.updated += 1;
            continue;
        }
        if mailbox.rules.len() >= MAX_RULES {
            merged.skipped += 1;
            continue;
        }
        let server = fresh(remote.sequence);
        let id = mailbox.alloc_id();
        mailbox.rules.push(Rule {
            id,
            name: remote.name.clone(),
            enabled: remote.enabled,
            conditions: remote.conditions.clone(),
            exceptions: remote.exceptions.clone(),
            actions,
            stop: remote.stop,
            account,
            keep: Keep::Server,
            server: Some(server),
            ..Default::default()
        });
        merged.added += 1;
    }
    // Read whole, the server doesn't have the rules whose answer was lost: they are sent again.
    if download.complete && download.rules.len() <= MAX_SERVER_RULES {
        for rule in mailbox.rules.iter_mut().filter(|r| r.account == account && r.unanswered && r.waiting()) {
            rule.unanswered = false;
            merged.updated += 1;
        }
        mailbox.rule_gone.retain(|g| !(g.account == account && g.made.is_some()));
    }
    // What the server no longer has: only when the download says it showed every rule there is.
    if download.complete && download.rules.len() <= MAX_SERVER_RULES {
        let missing: Vec<Id> = known.iter().filter(|(remote, _)| !seen.contains(*remote)).map(|(_, id)| *id).collect();
        for id in missing {
            let Some(i) = mailbox.rules.iter().position(|r| r.id == id) else { continue };
            // Deleted elsewhere: that wins over a switch or a move here, which is said.
            let rule = mailbox.rules.remove(i);
            if rule.changed_here() {
                merged.say(deleted_elsewhere(&rule.name));
            }
            merged.removed += 1;
        }
    }
    in_server_order(mailbox, account);
    Ok(merged)
}

/// Whether `rule` is one the server doesn't let be changed, moved here and not there yet.
fn moving_locked(rule: &Rule) -> bool {
    rule.read_only() && rule.server.as_ref().is_some_and(|s| !s.id.is_empty() && s.sequence != s.synced_sequence)
}

/// Put the rules the server of `account` has in the order they stand there, in the places they
/// take among the mailbox's rules.
fn in_server_order(mailbox: &mut Mailbox, account: Id) {
    let slots: Vec<usize> = mailbox.rules.iter().enumerate().filter(|(_, r)| r.account == account && r.on_server()).map(|(i, _)| i).collect();
    let mut rules: Vec<Rule> = slots.iter().filter_map(|i| mailbox.rules.get(*i).cloned()).collect();
    rules.sort_by_key(|r| r.server.as_ref().map_or(0, |s| s.sequence));
    for (slot, rule) in slots.into_iter().zip(rules) {
        if let Some(place) = mailbox.rules.get_mut(slot) {
            *place = rule;
        }
    }
}

/// A rule as it went to the server, as the mailbox keeps it ([`RuleOutcome::body`]).
struct Sent {
    /// The parts that went; none: all of it.
    parts: Vec<RulePart>,
    name: String,
    conditions: Vec<Condition>,
    exceptions: Vec<Condition>,
    /// `None` when a folder it moves or copies mail to is no longer known here: what went can't
    /// be said of the actions, which are then not taken as sent.
    actions: Option<Vec<Action>>,
    stop: bool,
}

impl Sent {
    fn of(mailbox: &Mailbox, account: Id, body: &RemoteRule, parts: &[RulePart]) -> Sent {
        let (actions, unknown) = local_of(mailbox, account, body);
        Sent {
            parts: parts.to_vec(),
            name: body.name.clone(),
            conditions: body.conditions.clone(),
            exceptions: body.exceptions.clone(),
            actions: unknown.is_empty().then_some(actions),
            stop: body.stop,
        }
    }

    /// The server has it: it is what was last synced, in the owner's spelling and order where
    /// `rule` (as it is now) says the same, so that only a change made since differs.
    fn baseline(&self, server: &mut ServerRule, rule: &Rule) {
        if self.went(RulePart::Name) {
            server.synced_name.clone_from(&self.name);
        }
        let spelt = |now: &[Condition], went: &[Condition]| if same_conditions(now, went) { now.to_vec() } else { went.to_vec() };
        if self.went(RulePart::Conditions) {
            server.synced_conditions = spelt(&rule.conditions, &self.conditions);
        }
        if self.went(RulePart::Exceptions) {
            server.synced_exceptions = spelt(&rule.exceptions, &self.exceptions);
        }
        if self.went(RulePart::Actions) {
            if let Some(actions) = &self.actions {
                server.synced_actions = if same_actions(&rule.actions, actions) { rule.actions.clone() } else { actions.clone() };
            }
            server.synced_stop = self.stop;
        }
    }

    /// Whether `part` went.
    fn went(&self, part: RulePart) -> bool {
        self.parts.is_empty() || self.parts.contains(&part)
    }
}

/// Take in what a server made of the changes it was told. Not an undo step.
pub fn apply_rule_outcomes(mailbox: &mut Mailbox, uploaded: &RulesUploaded) -> Result<Merged, CmdError> {
    let account = owner(mailbox, uploaded.account, &uploaded.email)?.id;
    if !mailbox.keeps_rules(account) {
        return Err(bad("that account doesn't keep its rules on its server"));
    }
    let mut merged = Merged::default();
    let mut failed = 0usize;
    for outcome in uploaded.outcomes.iter().take(MAX_OUTCOMES) {
        let mut outcome = outcome.clone();
        outcome.tidy();
        let why = if outcome.error.is_empty() { String::new() } else { format!(": {}", outcome.error) };
        let at = mailbox.rules.iter().position(|r| r.id == outcome.rule && r.account == account);
        let name = at.and_then(|i| mailbox.rules.get(i)).map(|r| r.name.clone()).unwrap_or_default();
        // What went, as the host gives it back ([`RuleOutcome::body`]): a switch or a place it
        // doesn't say went only when the change said it.
        let sent = outcome.body.as_ref().map(|body| Sent::of(mailbox, account, body, &outcome.parts));
        let (sent_enabled, sent_sequence) = (outcome.enabled, outcome.sequence);
        match (outcome.kind, outcome.result) {
            (RuleOpKind::Delete, RuleResult::Done | RuleResult::Gone | RuleResult::Refused) => {
                mailbox.rule_gone.retain(|g| !(g.account == account && g.id == outcome.id));
                if outcome.result == RuleResult::Refused {
                    merged.say(format!("A deleted rule couldn't be deleted from the server{why}"));
                }
                merged.removed += 1;
            }
            (RuleOpKind::Create, RuleResult::Done) => {
                let (enabled, sequence) = (outcome.enabled.unwrap_or(true), outcome.sequence.unwrap_or(0));
                // An id another rule here has already (a server that says so is not believed:
                // deleting the one would delete the other there) is no answer.
                let taken = mailbox.rules.iter().any(|r| r.account == account && r.server.as_ref().is_some_and(|s| s.id == outcome.id));
                if outcome.id.is_empty() || taken {
                    if let Some(rule) = at.and_then(|i| mailbox.rules.get_mut(i)) {
                        rule.unanswered = true;
                    }
                    failed += 1;
                } else if let Some(rule) = at.and_then(|i| mailbox.rules.get_mut(i)) {
                    // What the server has is what went, not the rule as it is now: a change made
                    // here since stays to be sent. Not knowing what went, nothing is taken as
                    // sent, and the rule goes again whole.
                    let mut server =
                        ServerRule { id: outcome.id.clone(), sequence, synced_enabled: enabled, synced_sequence: sequence, ..Default::default() };
                    if let Some(went) = &sent {
                        went.baseline(&mut server, rule);
                    }
                    rule.server = Some(server);
                    rule.refused.clear();
                    rule.unanswered = false;
                    merged.added += 1;
                } else {
                    // Deleted here while it was being made: the server is told to delete it.
                    forget_made(mailbox, account, outcome.rule);
                    if mailbox.rule_gone.len() < MAX_RULE_GONE {
                        mailbox.rule_gone.push(RuleGone { account, id: outcome.id.clone(), ..Default::default() });
                    }
                }
            }
            (RuleOpKind::Update, RuleResult::Done) => {
                if let Some(rule) = at.and_then(|i| mailbox.rules.get_mut(i)) {
                    let now = rule.clone();
                    if let Some(server) = rule.server.as_mut() {
                        if let Some(enabled) = sent_enabled {
                            server.synced_enabled = enabled;
                        }
                        if let Some(sequence) = sent_sequence {
                            server.synced_sequence = sequence;
                        }
                        // The server has what went (a change made here since stays to be sent); of
                        // a change that didn't say the rule whole, only its switch and place.
                        if let Some(went) = &sent {
                            went.baseline(server, &now);
                        }
                        merged.updated += 1;
                    }
                }
            }
            // The server no longer has it: deleted elsewhere, which wins over the change made here,
            // and is said.
            (RuleOpKind::Update, RuleResult::Gone) => {
                if let Some(i) = at {
                    mailbox.rules.remove(i);
                    merged.say(deleted_elsewhere(&name));
                    merged.removed += 1;
                }
            }
            // A rule the server doesn't let be changed, not moved there: it goes back to its place,
            // and the places not sent after it go back to the server's too.
            (RuleOpKind::Update, RuleResult::Refused) if at.and_then(|i| mailbox.rules.get(i)).is_some_and(moving_locked) => {
                for rule in mailbox.rules.iter_mut().filter(|r| r.account == account) {
                    if let Some(server) = rule.server.as_mut().filter(|s| !s.id.is_empty()) {
                        server.sequence = server.synced_sequence;
                    }
                }
                merged.say(format!("The server didn't let the rule \"{name}\" be moved{why}; the rules are back in the order the server has them"));
                failed += 1;
            }
            // Refused: the rule is as the server has it again, and that is said.
            (RuleOpKind::Update, RuleResult::Refused) => {
                // What went is put back as the server has it; a change made here since it went
                // wasn't refused, and stays to be sent.
                if let Some(rule) = at.and_then(|i| mailbox.rules.get_mut(i))
                    && let Some(server) = rule.server.as_mut()
                {
                    if sent_enabled == Some(rule.enabled) {
                        rule.enabled = server.synced_enabled;
                    }
                    if sent_sequence == Some(server.sequence) {
                        server.sequence = server.synced_sequence;
                    }
                    // (Not to a baseline there is none of, from before the server's parts were kept.)
                    if let Some(went) = sent.as_ref().filter(|_| !server.synced_conditions.is_empty()) {
                        if went.went(RulePart::Name) && rule.name == went.name {
                            rule.name.clone_from(&server.synced_name);
                        }
                        if went.went(RulePart::Conditions) && same_conditions(&rule.conditions, &went.conditions) {
                            rule.conditions.clone_from(&server.synced_conditions);
                        }
                        if went.went(RulePart::Exceptions) && same_conditions(&rule.exceptions, &went.exceptions) {
                            rule.exceptions.clone_from(&server.synced_exceptions);
                        }
                        if went.went(RulePart::Actions) {
                            if went.actions.as_ref().is_some_and(|a| same_actions(&rule.actions, a)) {
                                rule.actions.clone_from(&server.synced_actions);
                            }
                            if rule.stop == went.stop {
                                rule.stop = server.synced_stop;
                            }
                        }
                    }
                }
                merged.say(format!("The server didn't take the change to the rule \"{}\"{}", name, why));
                failed += 1;
            }
            (RuleOpKind::Create, RuleResult::Refused) => {
                // (An answer of 2xx with no name for it is a refusal too, and the server has that
                // one: it is still to be found and deleted.)
                if !(200..300).contains(&outcome.status) {
                    forget_made(mailbox, account, outcome.rule);
                }
                // (One deleted here meanwhile is kept nowhere, and that is what the owner wanted.)
                if let Some(rule) = at.and_then(|i| mailbox.rules.get_mut(i)) {
                    rule.keep = Keep::Here;
                    rule.unanswered = false;
                    rule.refused = if outcome.error.is_empty() { "it was refused".to_string() } else { outcome.error.clone() };
                    merged.say(format!("The server didn't take the rule \"{name}\"; it is kept on this computer{why}"));
                    failed += 1;
                }
            }
            (kind, RuleResult::Denied) => {
                // Refused before anything was made: it goes again once the account may.
                if kind == RuleOpKind::Create {
                    forget_made(mailbox, account, outcome.rule);
                    if let Some(rule) = at.and_then(|i| mailbox.rules.get_mut(i)) {
                        rule.unanswered = false;
                    }
                }
                merged.say(format!("This account may not change its rules on the server{why}"));
                failed += 1;
            }
            // No answer: the server may have made it.
            (RuleOpKind::Create, _) => {
                if let Some(rule) = at.and_then(|i| mailbox.rules.get_mut(i)) {
                    rule.unanswered = true;
                }
                failed += 1;
            }
            _ => failed += 1,
        }
    }
    // The rules just made stand where the server put them, after the others.
    in_server_order(mailbox, account);
    merged.skipped = failed;
    Ok(merged)
}

fn download_of<T: serde::de::DeserializeOwned>(v: &Value, name: &str) -> Result<T, CmdError> {
    let value = v.get(name).cloned().ok_or_else(|| bad(format!("`{name}` is required")))?;
    serde_json::from_value(value)
        .map_err(|e| bad(format!("`{name}`: {}", e.to_string().chars().filter(|c| !c.is_control()).take(MAX_SHOWN).collect::<String>())))
}

/// Take in the rules a host downloaded ([`merge_rules`]). Not an undo step, as `sync.applyTasks`.
pub fn apply_rules(s: &mut Session, download: &RulesDownload) -> Result<Merged, CmdError> {
    let lost: Vec<Id> = s.mailbox.rules.iter().filter(|r| r.unanswered && r.waiting()).map(|r| r.id).collect();
    let merged = merge_rules(&mut s.mailbox, download)?;
    // A rule whose answer was lost, taken as the server's: going back to a mailbox from before
    // would have it made again.
    if s.mailbox.rules.iter().any(|r| lost.contains(&r.id) && r.on_server()) {
        s.forget_history();
    }
    if merged.changed() {
        s.mailbox_changed();
    }
    Ok(merged)
}

/// Take in what a host heard from the server ([`apply_rule_outcomes`]).
pub fn apply_rule_changes(s: &mut Session, uploaded: &RulesUploaded) -> Result<Merged, CmdError> {
    let merged = apply_rule_outcomes(&mut s.mailbox, uploaded)?;
    // What a server was told can't be undone there: going back to a mailbox from before would
    // undo it here only (the to-dos do the same), one that may have made a rule would have it made
    // again, and one deleted here since, undone and done again, would be looked for there again.
    let told = |o: &RuleOutcome| matches!(o.result, RuleResult::Done | RuleResult::Gone) || o.kind == RuleOpKind::Create;
    if uploaded.outcomes.iter().any(told) {
        s.forget_history();
    }
    s.mailbox_changed();
    Ok(merged)
}

fn apply_rules_command(s: &mut Session, v: &Value) -> CmdResult {
    let download = download_of::<RulesDownload>(v, "download")?;
    let merged = apply_rules(s, &download)?;
    Ok(json!({
        "added": merged.added, "updated": merged.updated, "removed": merged.removed, "unchanged": merged.unchanged,
        "skipped": merged.skipped, "complete": download.complete,
    }))
}

fn apply_rule_changes_command(s: &mut Session, v: &Value) -> CmdResult {
    let uploaded = download_of::<RulesUploaded>(v, "result")?;
    let merged = apply_rule_changes(s, &uploaded)?;
    Ok(json!({"done": merged.added + merged.updated + merged.removed, "failed": merged.skipped, "messages": merged.messages}))
}

fn rule_changes_command(s: &mut Session, v: &Value) -> CmdResult {
    let account = crate::p::req_id(v, "account")?;
    let upload = rule_upload(&s.mailbox, account)?;
    serde_json::to_value(upload).map_err(|e| fail(e.to_string()))
}

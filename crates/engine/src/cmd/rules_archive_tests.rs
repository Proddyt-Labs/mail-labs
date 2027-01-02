// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2276: an online archive (#1818) has no rules of its own, so its owner's are its rules. One
//! made with the archive's mail is the owner's, Run Rules Now over the archive runs the owner's,
//! and an agent's question says so and names the archive's folders apart from the owner's.

use mailcraft_model::{Address, Id, Message};
use serde_json::json;

use crate::Session;
use crate::agent::{Access, Class, classify, describe};

/// An Exchange server account, its online archive with a folder "2019" holding a message from
/// kit@example.org, and a folder "Kept" of the owner's: the owner, the archive, its "2019", the
/// message and "Kept".
fn session() -> (Session, Id, Id, Id, Id, Id) {
    let mut s = Session::at(Default::default(), 1_791_993_600, 0);
    let ews = json!({"url": "https://mail.corp.example/EWS/Exchange.asmx"});
    let owner = s.run("account.add", &json!({"email": "ada@corp.example", "kind": "exchange", "ews": ews})).unwrap()["id"].as_u64().unwrap();
    let archive = s.mailbox.add_archive(owner).unwrap();
    let old = s.mailbox.add_folder(archive, None, "2019").unwrap();
    let kept = s.mailbox.add_folder(owner, None, "Kept").unwrap();
    let m = Message { folder: old, account: archive, from: Address::new("Kit", "kit@example.org"), subject: "Budget".into(), ..Default::default() };
    let m = s.mailbox.add_message(m).unwrap();
    (s, owner, archive, old, m, kept)
}

fn account_of(s: &Session, rule: Id) -> Option<Id> {
    s.mailbox.rules.iter().find(|r| r.id == rule).map(|r| r.account)
}

/// Always Move Messages From on the archive's mail (an agent's, a script's): the owner's rule,
/// run at once over the archive's mail as over any folder's, and on the owner's new mail after.
#[test]
fn a_rule_made_from_the_archives_mail_is_its_owners() {
    let (mut s, owner, _, old, m, kept) = session();
    let made = s.run("rules.fromMessage", &json!({"id": m, "folder": kept})).unwrap();
    let rule = made["id"].as_u64().unwrap();
    assert_eq!(account_of(&s, rule), Some(owner));
    assert_eq!(made["matched"], 1, "run over the archive's mail at once");
    assert!(s.mailbox.rules_in_order(owner).iter().any(|i| s.mailbox.rules[*i].id == rule), "and on the owner's new mail");
    // So is one made with a folder of the archive in view, or with the archive named.
    s.view.folder = old;
    let words = |name: &str| json!({"name": name, "conditions": [{"type": "subjectContains", "value": "Budget"}], "actions": [{"type": "markRead"}]});
    let in_view = s.run("rules.add", &words("In view")).unwrap()["id"].as_u64().unwrap();
    let mut named = words("Named");
    named["account"] = json!(s.mailbox.archive_of(owner).unwrap().id);
    let named = s.run("rules.add", &named).unwrap()["id"].as_u64().unwrap();
    assert_eq!([account_of(&s, in_view), account_of(&s, named)], [Some(owner); 2]);
}

/// A file can leave an online archive with no owner, and nothing else: a rule made with its folder
/// in view and no account named is refused, as one named for it is, never one for every account.
#[test]
fn with_only_an_archive_whose_owner_is_gone_a_new_rule_is_refused() {
    let (mut s, owner, archive, old, _, _) = session();
    s.mailbox.accounts.retain(|a| a.id != owner);
    s.view.folder = old;
    let before = s.mailbox.rules.clone();
    let rule = json!({"name": "Read", "conditions": [{"type": "toMe"}], "actions": [{"type": "markRead"}]});
    assert!(s.run("rules.add", &rule).is_err());
    let mut named = rule.clone();
    named["account"] = json!(archive);
    assert!(s.run("rules.add", &named).is_err());
    assert_eq!(s.mailbox.rules, before);
}

/// Run Rules Now over a folder of the archive runs the owner's rules there, one or all.
#[test]
fn run_rules_now_over_the_archive_runs_its_owners_rules() {
    let (mut s, owner, _, old, m, _) = session();
    let rule =
        json!({"name": "Read", "account": owner, "conditions": [{"type": "subjectContains", "value": "Budget"}], "actions": [{"type": "markRead"}]});
    let rule = s.run("rules.add", &rule).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.run("rules.run", &json!({"folder": old})).unwrap()["matched"], 1);
    assert!(s.mailbox.message(m).unwrap().read);
    s.mailbox.message_mut(m).unwrap().read = false;
    assert_eq!(s.run("rules.run", &json!({"folder": old, "id": rule})).unwrap()["matched"], 1);
    assert!(s.mailbox.message(m).unwrap().read);
}

/// An agent's question about Run Rules Now over the archive names the owner's rule that runs and
/// the server it moves the archive's mail onto (another account's), and asks as a send; one about
/// a rule moving mail into the archive's "2019" says whose archive it is, not as if it were the
/// owner's own "2019".
#[test]
fn an_agents_question_says_the_owners_rules_run_and_names_the_archive() {
    let (mut s, owner, _, old, m, _) = session();
    let other = s.run("account.add", &json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let theirs = s.mailbox.add_folder(other, None, "Kept").unwrap();
    let file = json!({"name": "File", "account": owner, "server": false, "conditions": [{"type": "subjectContains", "value": "Budget"}], "actions": [{"type": "moveTo", "value": theirs}]});
    s.run("rules.add", &file).unwrap();
    let run = json!({"folder": old});
    let said = describe(&s, "rules.run", &run);
    assert!(said.contains("\u{201c}2019\u{201d} in the online archive of ada@corp.example"), "{said}");
    assert!(said.contains("onto the server of noor@example.org"), "{said}");
    assert!(matches!(classify(&s, "rules.run", &run), Access::Owner(Class::Send)), "{:?}", classify(&s, "rules.run", &run));
    let into = json!({"name": "Old", "account": owner, "conditions": [{"type": "subjectContains", "value": "2019"}], "actions": [{"type": "moveTo", "value": old}]});
    let said = describe(&s, "rules.add", &into);
    assert!(said.contains("\u{201c}2019\u{201d} in the online archive of ada@corp.example"), "{said}");
    let said = describe(&s, "rules.fromMessage", &json!({"id": m, "folder": old}));
    assert!(said.contains("\u{201c}2019\u{201d} in the online archive of ada@corp.example"), "{said}");
}

/// The owner's yes to an agent's Run Rules Now over the archive is bound to the owner's rules as
/// they were when asked, which are what runs there: one switched on since makes it ask again.
#[test]
fn run_rules_nows_yes_over_the_archive_is_bound_to_its_owners_rules() {
    use crate::agent::bind::Shown;
    use crate::agent::{Verdict, check};
    let (mut s, owner, _, old, _, _) = session();
    let rule =
        json!({"name": "Read", "account": owner, "conditions": [{"type": "subjectContains", "value": "Budget"}], "actions": [{"type": "markRead"}]});
    let rule = s.run("rules.add", &rule).unwrap()["id"].as_u64().unwrap();
    s.run("rules.enable", &json!({"id": rule, "value": false})).unwrap();
    let params = json!({"folder": old});
    let Verdict::Ask(_, what) = check(&s, "rules.run", &params, &[]) else { panic!("asked") };
    let shown = Shown::new(&s, "rules.run", &params, &what).unwrap();
    assert!(shown.check(&s, "rules.run", &params).is_ok());
    s.run("rules.enable", &json!({"id": rule, "value": true})).unwrap();
    assert!(shown.check(&s, "rules.run", &params).is_err(), "a rule of the owner's switched on since");
    // And the owner's rules are the archive's to an agent that lists them.
    let listed = s.run("rules.list", &json!({"account": s.mailbox.archive_of(owner).unwrap().id})).unwrap();
    assert_eq!(listed["rules"].as_array().map(Vec::len), Some(1), "{listed}");
}

/// The owner's yes to an agent's Run Rules Now over the archive holds only while the archive's
/// mail reads to the owner's rules as it did when asked: a subject changed meanwhile (by a run
/// from the server, say) so that one of them now matches makes it ask again, as over any folder.
#[test]
fn run_rules_nows_yes_over_the_archive_doesnt_hold_for_mail_that_reads_otherwise_since() {
    use crate::agent::bind::Shown;
    use crate::agent::{Verdict, check};
    let (mut s, owner, _, old, m, _) = session();
    let other = s.run("account.add", &json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let theirs = s.mailbox.add_folder(other, None, "Kept").unwrap();
    let away = json!({"name": "Away", "account": owner, "conditions": [{"type": "subjectContains", "value": "Tax"}], "actions": [{"type": "moveTo", "value": theirs}]});
    s.run("rules.add", &away).unwrap();
    let params = json!({"folder": old});
    let Verdict::Ask(_, what) = check(&s, "rules.run", &params, &[]) else { panic!("asked") };
    let shown = Shown::new(&s, "rules.run", &params, &what).unwrap();
    assert!(shown.check(&s, "rules.run", &params).is_ok());
    s.mailbox.message_mut(m).unwrap().subject = "Tax return".into();
    assert!(shown.check(&s, "rules.run", &params).is_err(), "the rule now matches mail it matched none of when asked");
}

/// Edit Rule with the archive named as `account` edits the owner's rule, as `rules.add` and
/// `rules.list` take the archive for its owner; another account named is still refused.
#[test]
fn edit_rule_takes_the_archive_named_for_its_owner() {
    let (mut s, owner, archive, _, _, _) = session();
    let rule =
        json!({"name": "Read", "account": owner, "conditions": [{"type": "subjectContains", "value": "Budget"}], "actions": [{"type": "markRead"}]});
    let rule = s.run("rules.add", &rule).unwrap()["id"].as_u64().unwrap();
    s.run("rules.edit", &json!({"id": rule, "account": archive, "name": "Read it"})).unwrap();
    assert!(s.mailbox.rules.iter().any(|r| r.id == rule && r.account == owner && r.name == "Read it"));
    let other = s.run("account.add", &json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    assert!(s.run("rules.edit", &json!({"id": rule, "account": other, "name": "Theirs"})).is_err());
}

/// An agent's question names the archive of an owner with no address by the owner's name, as it
/// names any other account without one.
#[test]
fn an_agents_question_names_the_archive_of_an_owner_with_no_address_by_name() {
    let (mut s, owner, _, old, _, _) = session();
    let rule =
        json!({"name": "Read", "account": owner, "conditions": [{"type": "subjectContains", "value": "Budget"}], "actions": [{"type": "markRead"}]});
    s.run("rules.add", &rule).unwrap();
    let o = s.mailbox.account_mut(owner).unwrap();
    (o.email, o.name) = (String::new(), "Ada at work".into());
    let said = describe(&s, "rules.run", &json!({"folder": old}));
    assert!(said.contains("in the online archive of \u{201c}Ada at work\u{201d}"), "{said}");
}

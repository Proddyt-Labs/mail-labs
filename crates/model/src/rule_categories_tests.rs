// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A category a rule puts on mail goes on the list that mail uses (#2171): the one IMAP accounts
//! and this computer share, or an account's own, in the account the mail ends up in.

use crate::*;

const RED: Rgb = Rgb(200, 0, 0);

fn clock() -> RuleClock {
    RuleClock { now: 0, zone: crate::time::Zone::UTC, due_hour: 17 }
}

fn tagged(name: &str, color: Rgb) -> Category {
    Category { name: name.into(), color }
}

/// This computer's account, which uses the shared list, empty here, and a Microsoft account with
/// an empty list of its own.
fn mailbox() -> (Mailbox, Id, Id) {
    let mut mb = Mailbox::with_local_account("", "");
    let here = mb.accounts[0].id;
    let own = mb.add_account(Account { email: "a@example.org".into(), kind: AccountKind::Microsoft, ..Default::default() });
    mb.categories.clear();
    mb.account_categories.insert(own, Vec::new());
    (mb, here, own)
}

/// A rule for `account`'s mail "Weekly", after those there are.
fn rule(mb: &mut Mailbox, account: Id, actions: Vec<Action>) -> Id {
    let id = mb.alloc_id();
    let conditions = vec![Condition::SubjectContains(vec!["Weekly".into()])];
    mb.rules.push(Rule { id, enabled: true, account, conditions, actions, ..Default::default() });
    id
}

fn weekly(mb: &mut Mailbox, account: Id, categories: &[&str]) -> Id {
    let folder = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let categories = categories.iter().map(|c| c.to_string()).collect();
    mb.add_message(Message { folder, subject: "Weekly".into(), categories, ..Default::default() }).unwrap()
}

fn categorize(name: &str) -> Action {
    Action::Categorize(name.into())
}

#[test]
fn a_new_name_joins_the_shared_list_in_grey_once() {
    let (mut mb, here, own) = mailbox();
    rule(&mut mb, here, vec![categorize("Rule Made")]);
    for _ in 0..2 {
        let m = weekly(&mut mb, here, &[]);
        mb.apply_rules(m, &clock());
        assert_eq!(mb.message(m).unwrap().categories, ["Rule Made"]);
    }
    assert_eq!(mb.categories, [tagged("Rule Made", GREY_CATEGORY)]);
    assert!(mb.categories_of(own).is_empty(), "another account's own list is left alone");
}

#[test]
fn a_name_on_the_list_is_put_on_in_the_lists_spelling() {
    let (mut mb, here, _) = mailbox();
    mb.categories = vec![tagged("Büro", RED)];
    rule(&mut mb, here, vec![categorize("BÜRO")]);
    let new = weekly(&mut mb, here, &["Other"]);
    let had = weekly(&mut mb, here, &["büro"]);
    for m in [new, had] {
        mb.apply_rules(m, &clock());
    }
    assert_eq!(mb.message(new).unwrap().categories, ["Other", "Büro"]);
    assert_eq!(mb.message(had).unwrap().categories, ["büro"], "one it had stays as it was");
    assert_eq!(mb.categories, [tagged("Büro", RED)]);
}

/// Mail a rule categorized before #2171 carries a name that is on no list: running the rule over
/// it again lists the name, as the rule spells it, and changes no message.
#[test]
fn a_name_the_mail_has_already_joins_the_list_when_the_rule_runs_again() {
    let (mut mb, here, _) = mailbox();
    let id = rule(&mut mb, here, vec![categorize("Rule Made")]);
    let m = weekly(&mut mb, here, &["RULE made", "The sender's"]);
    let before = mb.message(m).unwrap().clone();
    assert!(!mb.run_rule(m, id, &clock()), "nothing of the message changed");
    assert_eq!(*mb.message(m).unwrap(), before);
    assert_eq!(mb.categories, [tagged("Rule Made", GREY_CATEGORY)]);
}

#[test]
fn a_name_the_rule_takes_off_again_joins_no_list() {
    let (mut mb, here, _) = mailbox();
    rule(&mut mb, here, vec![categorize("Rule Made"), Action::ClearCategories]);
    let m = weekly(&mut mb, here, &[]);
    mb.apply_rules(m, &clock());
    assert!(mb.message(m).unwrap().categories.is_empty() && mb.categories.is_empty());
}

#[test]
fn a_full_list_and_a_name_that_is_none_leave_the_list_as_it_is() {
    let (mut mb, here, _) = mailbox();
    let long = "x".repeat(400);
    rule(&mut mb, here, vec![categorize(&long), categorize("\t"), categorize("Rule\tMade")]);
    let m = weekly(&mut mb, here, &[]);
    mb.apply_rules(m, &clock());
    // A name longer than a list takes isn't cut into another one; a control character is a space.
    assert_eq!(mb.categories, [tagged("Rule Made", GREY_CATEGORY)]);
    assert_eq!(mb.message(m).unwrap().categories, [long.as_str(), "\t", "Rule Made"]);

    mb.categories = (0..MAX_MADE_CATEGORIES).map(|i| tagged(&format!("c{i}"), RED)).collect();
    let m = weekly(&mut mb, here, &[]);
    mb.apply_rules(m, &clock());
    assert_eq!(mb.categories.len(), MAX_MADE_CATEGORIES);
    assert!(mb.message(m).unwrap().has_category("Rule Made"), "the mail carries it all the same");
}

/// A list kept in step with a server that MailCraft may not change takes nothing; one it may
/// change takes the name, to go there.
#[test]
fn a_read_only_list_takes_nothing() {
    for writable in [false, true] {
        let (mut mb, _, own) = mailbox();
        mb.take_server_categories(own, &[tagged("Red", RED)], true);
        if writable {
            mb.category_writes.insert(own);
        }
        rule(&mut mb, own, vec![categorize("Rule Made")]);
        let m = weekly(&mut mb, own, &[]);
        mb.apply_rules(m, &clock());
        assert_eq!(mb.message(m).unwrap().categories, ["Rule Made"]);
        assert_eq!(mb.category_of(own, "Rule Made").is_some(), writable);
        assert!(mb.categories.is_empty());
    }
}

/// Moved or copied into another account by the same rule or by one after it, the mail's category
/// is on that account's list too; put on by the rule that takes it there, in that list's spelling.
#[test]
fn mail_taken_into_another_account_has_its_category_listed_there() {
    for copied in [false, true] {
        for by_a_later_rule in [false, true] {
            let (mut mb, here, own) = mailbox();
            mb.account_categories.insert(own, vec![tagged("ZETA", RED)]);
            let into = mb.add_folder(own, None, "Kept").unwrap();
            let take = if copied { Action::CopyTo(into) } else { Action::MoveTo(into) };
            let put_on = vec![categorize("Zeta"), categorize("Eta")];
            if by_a_later_rule {
                rule(&mut mb, here, put_on);
                rule(&mut mb, here, vec![take]);
            } else {
                rule(&mut mb, here, [put_on, vec![take]].concat());
            }
            let m = weekly(&mut mb, here, &["The sender's"]);
            mb.apply_rules(m, &clock());
            let case = format!("copied: {copied}, by a later rule: {by_a_later_rule}");
            assert_eq!(mb.categories_of(own), [tagged("ZETA", RED), tagged("Eta", GREY_CATEGORY)], "{case}");
            let there = mb.messages_in(into).next().unwrap();
            let spelled = if by_a_later_rule { "Zeta" } else { "ZETA" };
            assert_eq!(there.categories, ["The sender's", spelled, "Eta"], "{case}");
            let listed_here = copied || by_a_later_rule;
            assert_eq!(mb.categories.len(), if listed_here { 2 } else { 0 }, "{case}");
            if copied {
                assert_eq!(mb.message(m).unwrap().categories, ["The sender's", "Zeta", "Eta"], "{case}");
            }
        }
    }
}

/// A copy into another account that waits for the message to be here whole (#566), made after an
/// earlier rule categorized it: the name is on that account's list, also when the owner renamed
/// the category, or switched off or deleted that rule, while the copy waited.
#[test]
fn a_copy_that_waited_has_an_earlier_rules_category_listed_there() {
    for meanwhile in ["nothing", "renamed", "other letters", "switched off", "deleted"] {
        let (mut mb, a, own) = mailbox();
        let into = mb.add_folder(own, None, "Kept").unwrap();
        let first = rule(&mut mb, a, vec![categorize("Project")]);
        rule(&mut mb, a, vec![Action::CopyTo(into)]);
        let m = weekly(&mut mb, a, &["The sender's"]);
        mb.message_mut(m).unwrap().unfetched = true;
        mb.apply_rules(m, &clock());
        assert_eq!((mb.messages_in(into).count(), mb.categories_of(own).len()), (0, 0), "the copy waits");
        let mut name = "Project";
        match meanwhile {
            "renamed" => name = "Office",
            "other letters" => name = "PROJECT",
            "switched off" => mb.rules.iter_mut().find(|r| r.id == first).unwrap().enabled = false,
            "deleted" => mb.rules.retain(|r| r.id != first),
            _ => {}
        }
        if name != "Project" {
            mb.rename_category(a, "Project", name).unwrap();
        }
        let mut mb: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
        mb.message_mut(m).unwrap().unfetched = false;
        mb.run_waiting_rules(m, &clock());
        assert_eq!(mb.messages_in(into).next().unwrap().categories, ["The sender's", name], "{meanwhile}");
        assert_eq!(mb.categories_of(own), [tagged(name, GREY_CATEGORY)], "{meanwhile}");
        assert_eq!(mb.categories, [tagged(name, GREY_CATEGORY)], "{meanwhile}");
    }
}

/// Many rules that give the same few names are as many as the names, however often they are given.
#[test]
fn names_given_over_and_over_leave_room_for_a_later_one() {
    let (mut mb, a, own) = mailbox();
    let into = mb.add_folder(own, None, "Kept").unwrap();
    for _ in 0..MAX_RULES - 2 {
        rule(&mut mb, a, vec![categorize("A"), categorize("b"), categorize("B")]);
    }
    rule(&mut mb, a, vec![categorize("Project")]);
    rule(&mut mb, a, vec![Action::CopyTo(into)]);
    let m = weekly(&mut mb, a, &[]);
    mb.message_mut(m).unwrap().unfetched = true;
    mb.apply_rules(m, &clock());
    assert_eq!(mb.message(m).unwrap().rules_waiting.as_ref().unwrap().categorized, ["A", "b", "Project"]);
    mb.message_mut(m).unwrap().unfetched = false;
    mb.run_waiting_rules(m, &clock());
    assert_eq!(mb.categories_of(own).iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["A", "b", "Project"]);
}

/// Only what the rules that acted gave it is listed there: not a name the mail came with, though
/// a rule that didn't take it, or is off here while its server still has it on, gives it too.
#[test]
fn a_name_no_rule_gave_isnt_listed_where_the_mail_goes() {
    for now in [false, true] {
        let (mut mb, here, own) = mailbox();
        let into = mb.add_folder(own, None, "Kept").unwrap();
        rule(&mut mb, here, vec![categorize("Elsewhere")]);
        mb.rules[0].conditions = vec![Condition::SubjectContains(vec!["Monthly".into()])];
        rule(&mut mb, here, vec![categorize("Off here")]);
        mb.rules[1].enabled = false;
        if now {
            mb.rules[1].server = Some(ServerRule { id: "r1".into(), synced_enabled: true, ..Default::default() });
        }
        rule(&mut mb, here, vec![Action::MoveTo(into)]);
        let m = weekly(&mut mb, here, &["Elsewhere", "Off here"]);
        mb.run_rules(m, now, &clock());
        assert_eq!(mb.messages_in(into).count(), 1);
        assert!(mb.categories_of(own).is_empty() && mb.categories.is_empty());
    }
}

/// A rule run alone lists what it names itself, not what another rule may have put on before.
#[test]
fn a_rule_run_alone_lists_only_its_own_names() {
    let (mut mb, here, own) = mailbox();
    let into = mb.add_folder(own, None, "Kept").unwrap();
    rule(&mut mb, here, vec![categorize("Another rule's")]);
    let alone = rule(&mut mb, here, vec![categorize("Its own"), Action::MoveTo(into)]);
    let m = weekly(&mut mb, here, &["Another rule's"]);
    assert!(mb.run_rule(m, alone, &clock()));
    assert_eq!(mb.categories_of(own), [tagged("Its own", GREY_CATEGORY)]);
    assert!(mb.categories.is_empty());
}

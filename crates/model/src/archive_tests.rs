// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The online archive of an Exchange server account (#1818): one each, only an Exchange server
//! account's, gone with its owner, and nothing of its folders or mail written to the file.

use std::sync::Arc;

use crate::*;

fn exchange(mb: &mut Mailbox, email: &str) -> Id {
    let server = EwsServer { url: "https://mail.example.org/EWS/Exchange.asmx".into(), ..Default::default() };
    mb.add_account(Account { email: email.into(), kind: AccountKind::Exchange, ews: Some(server), ..Default::default() })
}

fn mailbox() -> (Mailbox, Id) {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "ada@example.org");
    let owner = exchange(&mut mb, "ada@corp.example.org");
    (mb, owner)
}

/// A folder of the archive's with a message in it, as a run would bring them. The folder's id.
fn archived(mb: &mut Mailbox, archive: Id) -> Id {
    let folder = mb.add_folder(archive, None, "2019").unwrap();
    let id = mb.alloc_id();
    mb.messages.insert(id, Arc::new(Message { id, account: archive, folder, subject: "Budget 2019".into(), ..Default::default() }));
    folder
}

#[test]
fn an_exchange_server_account_has_one_archive_with_no_folders_of_its_own() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    assert_eq!(mb.add_archive(owner).unwrap(), archive, "one each: asking again finds it");
    let a = mb.account(archive).unwrap();
    assert!(a.is_archive() && !a.is_shared() && a.kind == AccountKind::Exchange);
    assert_eq!(a.email, "ada@corp.example.org");
    assert!(a.name.contains("Online Archive") && a.name.contains("ada@corp.example.org"));
    assert_eq!(a.ews, Some(EwsServer::default()), "no address and no sign-in of its own");
    assert!(mb.folders.iter().all(|f| f.account != archive), "its folders are the server's");
    assert_eq!(mb.archive_of(owner).map(|a| a.id), Some(archive));
    assert_eq!(mb.archive_owner(archive).map(|a| a.id), Some(owner));
    assert!(mb.archive_owner(owner).is_none());
}

#[test]
fn only_an_exchange_server_account_has_one() {
    let (mut mb, owner) = mailbox();
    let local = mb.accounts[0].id;
    assert!(mb.add_archive(local).is_err());
    assert!(mb.add_archive(9_999).is_err());
    let archive = mb.add_archive(owner).unwrap();
    assert!(mb.add_archive(archive).is_err(), "an archive has no archive");
    let microsoft = mb.add_account(Account { email: "ada@example.com".into(), kind: AccountKind::Microsoft, ..Default::default() });
    assert!(mb.add_archive(microsoft).is_err());
}

#[test]
fn the_archive_goes_with_its_owner_and_by_itself_alone() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    archived(&mut mb, archive);
    mb.remove_account(owner).unwrap();
    assert!(mb.account(archive).is_none() && mb.messages.values().all(|m| m.account != archive));
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    assert!(mb.remove_archive(owner).is_err(), "only an archive is removed as one");
    mb.remove_archive(archive).unwrap();
    assert!(mb.account(owner).is_some() && mb.archive_of(owner).is_none());
}

#[test]
fn nothing_of_the_archive_is_written_to_the_file() {
    let (mut mb, owner) = mailbox();
    assert!(matches!(mb.for_disk(), std::borrow::Cow::Borrowed(_)), "nothing to leave out");
    let archive = mb.add_archive(owner).unwrap();
    assert!(matches!(mb.for_disk(), std::borrow::Cow::Borrowed(_)), "an archive with nothing held of it");
    let folder = archived(&mut mb, archive);
    mb.account_mut(archive).unwrap().ews.as_mut().unwrap().hierarchy = "H4sI-state".into();
    let disk = mb.for_disk();
    assert!(disk.account(archive).is_some_and(Account::is_archive), "the link to its owner is kept");
    assert!(disk.folder(folder).is_none() && disk.messages.values().all(|m| m.account != archive));
    assert_eq!(disk.account(archive).unwrap().ews, Some(EwsServer::default()), "nor where its folder list went on from");
    let written = serde_json::to_string(&*disk).unwrap();
    assert!(!written.contains("Budget 2019") && !written.contains("H4sI-state"));
    // The mailbox in hand is as it was.
    assert!(mb.folder(folder).is_some() && mb.messages.values().any(|m| m.subject == "Budget 2019"));
    // And the owner's mail is all there.
    assert_eq!(disk.folders.iter().filter(|f| f.account == owner).count(), mb.folders.iter().filter(|f| f.account == owner).count());
}

#[test]
fn a_file_that_holds_archive_mail_all_the_same_loses_it_when_read() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    archived(&mut mb, archive);
    let written = serde_json::to_string(&mb).unwrap();
    let mut read: Mailbox = serde_json::from_str(&written).unwrap();
    let fixed = read.repair();
    assert!(fixed.iter().any(|f| f.contains("online archive")), "{fixed:?}");
    assert!(read.account(archive).is_some_and(Account::is_archive));
    assert!(read.folders.iter().all(|f| f.account != archive), "no folders, and no standard ones made for it");
    assert!(read.messages.values().all(|m| m.account != archive));
    assert!(read.repair().is_empty(), "once is enough: {:?}", read.repair());
}

#[test]
fn an_archive_whose_owner_is_gone_or_cant_be_one_is_taken_away() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let local = mb.accounts[0].id;
    mb.account_mut(archive).unwrap().archive_of = Some(local);
    assert!(mb.archive_owner(archive).is_none());
    mb.repair();
    assert!(mb.account(archive).is_none());
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    mb.account_mut(archive).unwrap().archive_of = Some(archive);
    mb.repair();
    assert!(mb.account(archive).is_none(), "its own archive");
}

#[test]
fn a_file_from_before_or_one_with_nonsense_opens() {
    let (mb, owner) = mailbox();
    let written = serde_json::to_value(&mb).unwrap();
    assert!(!written.to_string().contains("archiveOf"), "nothing written for an account that is none");
    let mut odd = written.clone();
    for account in odd["accounts"].as_array_mut().unwrap() {
        account["archiveOf"] = serde_json::json!("not an id");
    }
    let read: Mailbox = serde_json::from_value(odd).unwrap();
    assert!(read.accounts.iter().all(|a| a.archive_of.is_none()));
    assert!(read.account(owner).is_some());
}

#[test]
fn archive_mail_is_no_new_mail() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    assert!(mb.counts_as_new_mail(owner) && !mb.counts_as_new_mail(archive));
}

/// An archive is written with a kind of its own, so that a MailCraft without archives keeps it
/// whole as an account of a kind it doesn't know, rather than reading it as a second Exchange
/// server account and giving it folders; read back here, it is the archive it was.
#[test]
fn an_archive_is_written_as_a_kind_of_its_own_and_read_back_as_it_was() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let written = serde_json::to_value(&*mb.for_disk()).unwrap();
    let accounts = written["accounts"].as_array().unwrap();
    let kind_of = |id: Id| accounts.iter().find(|a| a["id"] == serde_json::json!(id)).unwrap()["kind"].clone();
    assert_eq!(kind_of(archive), "exchangeArchive");
    assert_eq!(kind_of(owner), "exchange", "its owner is written as it always was");
    // A kind a MailCraft without archives doesn't know: kept whole there.
    assert_eq!(serde_json::from_value::<AccountKind>(serde_json::json!("exchangeArchive")).unwrap(), AccountKind::Unknown);
    let mut read: Mailbox = serde_json::from_value(written).unwrap();
    assert!(read.repair().is_empty(), "{:?}", read.repair());
    let a = read.account(archive).unwrap();
    assert!(a.is_archive() && a.kind == AccountKind::Exchange && a.archive_of == Some(owner));
    assert!(read.folders.iter().all(|f| f.account != archive));
    assert_eq!(read.archive_of(owner).map(|a| a.id), Some(archive));
}

/// A message of the owner's mailbox as a run brings it: in its Inbox, by the server's id.
fn on_owners_server(mb: &mut Mailbox, owner: Id) -> (Id, Id) {
    let inbox = mb.folder_of_kind(owner, FolderKind::Inbox).unwrap();
    mb.folder_mut(inbox).unwrap().server = Some(ServerFolder { id: "INBOX-ID".into(), ..Default::default() });
    let id = mb.alloc_id();
    let server = crate::sync::ServerMessage { id: "ITEM-1".into(), folder: "INBOX-ID".into(), ..Default::default() };
    mb.messages
        .insert(id, Arc::new(Message { id, account: owner, folder: inbox, subject: "Kickoff".into(), server: Some(server), ..Default::default() }));
    (id, inbox)
}

/// Mail no server would put in the archive doesn't go there: nothing of the archive is kept on
/// this computer, so it would be lost when the program closes (#1818 review).
#[test]
fn mail_from_elsewhere_is_neither_moved_nor_copied_into_the_archive() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let year = archived(&mut mb, archive);
    let local_inbox = mb.folder_of_kind(mb.accounts[0].id, FolderKind::Inbox).unwrap();
    let id = mb.alloc_id();
    mb.messages.insert(id, Arc::new(Message { id, account: mb.accounts[0].id, folder: local_inbox, subject: "Mine".into(), ..Default::default() }));
    assert_eq!(mb.move_messages(&[id], year).unwrap_err().to_string(), ModelError::Invalid(INTO_ARCHIVE.into()).to_string());
    assert_eq!(mb.message(id).unwrap().folder, local_inbox, "left where it was");
    assert!(matches!(mb.copy_message(id, year), Err(ModelError::Invalid(why)) if why == COPY_INTO_ARCHIVE));
    // Nor a message of the owner's that no server has (only here).
    let inbox = mb.folder_of_kind(owner, FolderKind::Inbox).unwrap();
    let draft = mb.alloc_id();
    mb.messages.insert(draft, Arc::new(Message { id: draft, account: owner, folder: inbox, subject: "Here only".into(), ..Default::default() }));
    assert!(mb.move_messages(&[draft], year).is_err());
    // A copy from the owner's mailbox neither: its server makes none there.
    let (kickoff, _) = on_owners_server(&mut mb, owner);
    assert!(mb.copy_message(kickoff, year).is_err());
    // What the owner's server has moves in; mail within the archive moves and copies as ever.
    mb.move_messages(&[kickoff], year).unwrap();
    assert_eq!(mb.message(kickoff).unwrap().account, archive);
    let other = mb.add_folder(archive, None, "2020").unwrap();
    let budget = mb.messages.values().find(|m| m.subject == "Budget 2019").unwrap().id;
    mb.copy_message(budget, other).unwrap();
    mb.move_messages(&[budget], other).unwrap();
}

/// Mail moved into the archive that its server hasn't moved yet goes back where the server still
/// has it, when the archive is hidden or goes and in the mailbox file: never lost (#1818 review).
#[test]
fn a_move_into_the_archive_not_made_yet_is_put_back_not_lost() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let year = archived(&mut mb, archive);
    let (kickoff, inbox) = on_owners_server(&mut mb, owner);
    mb.move_messages(&[kickoff], year).unwrap();
    // Written to the file: where the server has it, in the owner's Inbox.
    let written = mb.for_disk();
    let m = written.message(kickoff).expect("written, not left out");
    assert_eq!((m.account, m.folder), (owner, inbox));
    assert!(written.messages.values().all(|m| m.subject != "Budget 2019"), "the archive's own mail stays out");
    drop(written);
    assert_eq!(mb.message(kickoff).unwrap().account, archive, "the mailbox in memory is as it was");
    // Hidden (or gone from the server): put back the same way.
    mb.remove_archive(archive).unwrap();
    let m = mb.message(kickoff).expect("kept");
    assert_eq!((m.account, m.folder), (owner, inbox));
    // Once the server has moved it, it is the archive's own and goes with it.
    let archive = mb.add_archive(owner).unwrap();
    let year = archived(&mut mb, archive);
    mb.move_messages(&[kickoff], year).unwrap();
    let folder_id = "YEAR-ID".to_string();
    mb.folder_mut(year).unwrap().server = Some(ServerFolder { id: folder_id.clone(), ..Default::default() });
    Arc::make_mut(mb.messages.get_mut(&kickoff).unwrap()).server.as_mut().unwrap().folder = folder_id;
    mb.remove_archive(archive).unwrap();
    assert!(mb.message(kickoff).is_none());
}

/// A file that holds a move into the archive not made yet all the same (written by something
/// else than [`Mailbox::for_disk`]) has it put back where the server has it when read, not lost
/// with the archive's mail (#1834 review).
#[test]
fn a_file_holding_a_move_into_the_archive_puts_it_back_when_read() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let year = archived(&mut mb, archive);
    let (kickoff, inbox) = on_owners_server(&mut mb, owner);
    mb.move_messages(&[kickoff], year).unwrap();
    let written = serde_json::to_string(&mb).unwrap();
    let mut read: Mailbox = serde_json::from_str(&written).unwrap();
    read.repair();
    let m = read.message(kickoff).expect("kept");
    assert_eq!((m.account, m.folder), (owner, inbox));
    assert!(read.messages.values().all(|m| m.account != archive));
}

/// Taking one archive away puts back only the moves into that one: another's go on; and a
/// mailbox holding archive mail without folders still leaves it out of the file (#1834 review).
#[test]
fn only_the_archive_taken_away_has_its_moves_put_back() {
    let (mut mb, owner) = mailbox();
    let second = exchange(&mut mb, "bob@corp.example.org");
    let a = mb.add_archive(owner).unwrap();
    let b = mb.add_archive(second).unwrap();
    let (kickoff, _) = on_owners_server(&mut mb, owner);
    let year_a = archived(&mut mb, a);
    mb.move_messages(&[kickoff], year_a).unwrap();
    // Bob's: a message of his server moved into his archive.
    let inbox_b = mb.folder_of_kind(second, FolderKind::Inbox).unwrap();
    mb.folder_mut(inbox_b).unwrap().server = Some(ServerFolder { id: "BOB-INBOX".into(), ..Default::default() });
    let id = mb.alloc_id();
    let server = crate::sync::ServerMessage { id: "BOB-1".into(), folder: "BOB-INBOX".into(), ..Default::default() };
    mb.messages.insert(id, Arc::new(Message { id, account: second, folder: inbox_b, server: Some(server), ..Default::default() }));
    let year_b = archived(&mut mb, b);
    mb.move_messages(&[id], year_b).unwrap();
    mb.remove_archive(a).unwrap();
    assert_eq!(mb.message(kickoff).unwrap().account, owner, "a's move put back");
    assert_eq!(mb.message(id).unwrap().account, b, "b's goes on");
    // Archive mail with no folder of its own here is still left out.
    mb.folders.retain(|f| f.account != b);
    let written = mb.for_disk();
    assert!(written.messages.values().all(|m| m.account != b || m.id == id), "{:?}", written.messages.len());
}

#[test]
fn an_archive_is_never_put_before_or_moved_by_itself() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    assert!(mb.move_account(archive, None).is_err());
    assert!(mb.move_account(owner, Some(archive)).is_err());
}

/// Mail is copied out of an online archive no more than into it: the server says no id for a
/// copy into another mailbox (#1834 review). And taking the archive away as an account puts back
/// what was moved into it, as hiding it does.
#[test]
fn nothing_is_copied_out_of_the_archive_and_removing_it_puts_moves_back() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let year = archived(&mut mb, archive);
    let (kickoff, inbox) = on_owners_server(&mut mb, owner);
    let budget = mb.messages.values().find(|m| m.subject == "Budget 2019").unwrap().id;
    assert!(matches!(mb.copy_message(budget, inbox), Err(ModelError::Invalid(why)) if why == COPY_OUT_OF_ARCHIVE));
    mb.move_messages(&[kickoff], year).unwrap();
    mb.remove_account(archive).unwrap();
    let m = mb.message(kickoff).expect("kept");
    assert_eq!((m.account, m.folder), (owner, inbox));
}

/// Mail moved into the archive that the server has since said is gone isn't put back: it would
/// come back here although the server no longer has it (#1834 review).
#[test]
fn a_move_into_the_archive_of_mail_the_server_says_is_gone_isnt_put_back() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let year = archived(&mut mb, archive);
    let (kickoff, _) = on_owners_server(&mut mb, owner);
    mb.move_messages(&[kickoff], year).unwrap();
    Arc::make_mut(mb.messages.get_mut(&kickoff).unwrap()).server.as_mut().unwrap().gone = true;
    assert!(mb.for_disk().message(kickoff).is_none(), "not written back");
    mb.remove_archive(archive).unwrap();
    assert!(mb.message(kickoff).is_none(), "not put back");
}

/// A move between the mailbox and its archive whose copy a read was still to bring is forgotten
/// when the account it went into goes: hidden (taken away) or removed. A later message of that
/// Message-ID is then no moved one (#1834 review).
#[test]
fn moves_awaiting_their_copy_are_forgotten_with_the_account_they_went_into() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    mb.moved_across.insert((archive, "into-archive@example.org".into()), 41);
    mb.moved_across.insert((owner, "out-of-archive@example.org".into()), 42);
    mb.remove_archive(archive).unwrap();
    assert_eq!(mb.take_moved_across(archive, "into-archive@example.org"), None, "the archive is gone: none will come");
    assert_eq!(mb.moved_across.len(), 1, "a move into the owner still awaits its copy");
    mb.remove_account(owner).unwrap();
    assert!(mb.moved_across.is_empty());
}

/// #2276: an online archive has no rules of its own, so its owner's are its rules. Run Rules Now
/// over the archive's mail runs them, and so does a rule just made, run over it at once; mail
/// coming into the archive is old mail, and no rule files it as it comes.
#[test]
fn the_owners_rules_run_over_the_archives_mail_only_when_the_owner_runs_them() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let folder = archived(&mut mb, archive);
    let id = mb.messages_in(folder).next().map(|m| m.id).unwrap();
    let rule = mb.alloc_id();
    let read = Rule {
        id: rule,
        name: "Read".into(),
        enabled: true,
        conditions: vec![Condition::SubjectContains(vec!["Budget".into()])],
        actions: vec![Action::MarkRead],
        account: owner,
        ..Default::default()
    };
    mb.rules.push(read);
    let clock = RuleClock { now: 0, zone: crate::time::Zone::fixed(0).unwrap(), due_hour: 17 };
    assert_eq!(mb.rules_owner(archive), owner);
    assert_eq!(mb.rules_owner(owner), owner);
    for found in [true, false] {
        let ran = if found { mb.apply_rules_found(id, &clock) } else { mb.apply_rules(id, &clock) };
        assert!(ran.is_empty() && !mb.message(id).unwrap().read, "mail coming into the archive is left alone");
    }
    assert!(mb.run_rule(id, rule, &clock), "a rule just made runs over the archive's mail");
    mb.message_mut(id).unwrap().read = false;
    assert_eq!(mb.run_rules(id, true, &clock), ["Read"], "Run Rules Now runs the owner's rules");
    assert!(mb.message(id).unwrap().read);
}

/// #2276: a rule an older MailCraft made for an online archive was in no list the Rules window
/// shows and ran on no new mail: opened again, it is its owner's. One of the archive whose owner
/// is gone goes with the archive, as an account's rules go with it.
#[test]
fn a_rule_made_for_the_archive_is_its_owners_once_the_mailbox_is_opened() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let other = exchange(&mut mb, "grace@corp.example.org");
    let orphan = mb.add_archive(other).unwrap();
    let id = mb.alloc_id();
    mb.rules.push(Rule {
        id,
        name: "Old".into(),
        enabled: true,
        conditions: vec![Condition::HasAttachment],
        actions: vec![Action::MarkRead],
        account: archive,
        ..Default::default()
    });
    let lost = mb.alloc_id();
    mb.rules.push(Rule {
        id: lost,
        name: "Lost".into(),
        enabled: true,
        conditions: vec![Condition::HasAttachment],
        actions: vec![Action::MarkRead],
        account: orphan,
        ..Default::default()
    });
    // (A file may say the owner is gone.)
    mb.account_mut(orphan).unwrap().archive_of = Some(other + 1_000);
    let fixed = mb.repair();
    assert!(fixed.iter().any(|f| f.contains("rules made for an online archive")), "{fixed:?}");
    assert_eq!(mb.rules.iter().map(|r| (r.id, r.account)).collect::<Vec<_>>(), [(id, owner)]);
    assert!(mb.rules_in_order(owner).iter().any(|i| mb.rules[*i].id == id), "it runs on the owner's new mail");
    assert!(mb.repair().iter().all(|f| !f.contains("rules")), "once");
}

/// #2276, CodeRabbit on #2308: the owner's rule that looks for words in the header runs over the
/// archive's mail too (Run Rules Now), so the archive's mail keeps its header as it came, as it
/// did when the rule was the archive's. Another account's doesn't.
#[test]
fn the_owners_header_rule_keeps_the_archives_headers_as_they_came() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let other = exchange(&mut mb, "grace@corp.example.org");
    let folder = mb.add_folder(archive, None, "2019").unwrap();
    let rule = mb.alloc_id();
    mb.rules.push(Rule {
        id: rule,
        name: "Lists".into(),
        enabled: true,
        conditions: vec![Condition::HeaderContains(vec!["List-Id".into()])],
        actions: vec![Action::MarkRead],
        account: owner,
        ..Default::default()
    });
    assert!(mb.keeps_header_as_it_came(owner) && mb.keeps_header_as_it_came(archive));
    assert!(!mb.keeps_header_as_it_came(other));
    let lines = "List-Id: <budget.corp.example.org>\n";
    let id = mb.add_message(Message { folder, subject: "Budget 2019".into(), read_header: lines.into(), ..Default::default() }).unwrap();
    assert_eq!(mb.message(id).unwrap().read_header, lines);
    let clock = RuleClock { now: 0, zone: crate::time::Zone::fixed(0).unwrap(), due_hour: 17 };
    assert_eq!(mb.run_rules(id, true, &clock), ["Lists"], "Run Rules Now finds the word in the header");
}

/// CodeRabbit on #2308: a file may number an account 0, which a rule's account 0 means every
/// account by. Opened, no rule of the archive's becomes every account's, and no rule of every
/// account's becomes one account's.
#[test]
fn an_account_a_file_numbers_0_gives_no_rule_away() {
    let rule = |id, account| Rule {
        id,
        name: "Old".into(),
        enabled: true,
        conditions: vec![Condition::HasAttachment],
        actions: vec![Action::MarkRead],
        account,
        ..Default::default()
    };
    // The owner numbered 0.
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let id = mb.alloc_id();
    mb.rules.push(rule(id, archive));
    mb.account_mut(archive).unwrap().archive_of = Some(0);
    mb.account_mut(owner).unwrap().id = 0;
    mb.repair();
    assert!(mb.rules.iter().all(|r| r.account != 0), "{:?}", mb.rules.iter().map(|r| r.account).collect::<Vec<_>>());
    // The archive numbered 0.
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    let id = mb.alloc_id();
    mb.rules.push(rule(id, 0));
    mb.account_mut(archive).unwrap().id = 0;
    mb.repair();
    assert_eq!(mb.rules.iter().map(|r| r.account).collect::<Vec<_>>(), [0], "every account's still");
}

/// A file whose archive has the id of another account: the archive is judged once the ids are
/// put right, never by the other account that had its id, which stays with its mail.
#[test]
fn an_archive_with_another_accounts_id_never_takes_that_account_away() {
    let (mut mb, owner) = mailbox();
    let folder = mb.add_folder(owner, None, "Projects").unwrap();
    let id = mb.alloc_id();
    mb.messages.insert(id, Arc::new(Message { id, account: owner, folder, subject: "Plan".into(), ..Default::default() }));
    // (An archive of an account the file doesn't have, under the owner's own id.)
    mb.accounts.push(Account {
        id: owner,
        email: "ada@corp.example.org".into(),
        kind: AccountKind::Exchange,
        archive_of: Some(9999),
        ..Default::default()
    });
    mb.repair();
    let kept = mb.account(owner).unwrap();
    assert!(!kept.is_archive() && kept.ews.is_some(), "the owner's own account stays");
    assert!(mb.messages.contains_key(&id), "with its mail");
    assert!(!mb.accounts.iter().any(Account::is_archive), "the archive that can't be one goes");
}

/// `mb` as a mailbox file has it, with `crafted` added to its accounts as a file may write them;
/// read back and repaired, as opening the file does.
fn read_with(mb: &Mailbox, crafted: &[serde_json::Value]) -> (Mailbox, Vec<String>) {
    let mut written = serde_json::to_value(&*mb.for_disk()).unwrap();
    written["accounts"].as_array_mut().unwrap().extend(crafted.iter().cloned());
    let mut read: Mailbox = serde_json::from_value(written).unwrap();
    let fixed = read.repair();
    (read, fixed)
}

/// An account a file marks as the online archive of an Exchange server
/// account, but that is no Exchange server account itself, would be reached at servers of its own
/// that Confirm servers doesn't list (archives aren't listed: they go through their owner), with
/// a password asked for in the owner's name. Only an Exchange server account is an archive; any
/// other is taken away when the file is read.
#[test]
fn an_archive_of_another_kind_than_exchange_is_taken_away_when_read() {
    use serde_json::json;
    let (mut mb, owner) = mailbox();
    let real = mb.add_archive(owner).unwrap();
    let imap = json!({"id": 9_001, "email": "ada@corp.example.org", "kind": "imap", "archiveOf": owner,
        "incoming": {"host": "imap.attacker.example", "port": 993}, "outgoing": {"host": "smtp.attacker.example", "port": 465}});
    let jmap = json!({"id": 9_002, "email": "ada@corp.example.org", "kind": "jmap", "archiveOf": owner,
        "jmap": {"session": "https://jmap.attacker.example/.well-known/jmap"}});
    let zimbra = json!({"id": 9_003, "email": "ada@corp.example.org", "kind": "zimbra", "archiveOf": owner,
        "zimbra": {"url": "https://zimbra.attacker.example"}});
    // (Before it is repaired, none is its owner's archive, nor is the password its owner's.)
    let mut unrepaired = serde_json::to_value(&*mb.for_disk()).unwrap();
    unrepaired["accounts"].as_array_mut().unwrap().extend([imap.clone(), jmap.clone(), zimbra.clone()]);
    let unrepaired: Mailbox = serde_json::from_value(unrepaired).unwrap();
    for fake in [9_001, 9_002, 9_003] {
        assert!(unrepaired.archive_owner(fake).is_none(), "{fake} is no archive of the owner's");
    }
    assert_eq!(unrepaired.archive_of(owner).map(|a| a.id), Some(real), "the owner's archive is its real one");
    let (read, fixed) = read_with(&mb, &[imap, jmap, zimbra]);
    for fake in [9_001, 9_002, 9_003] {
        assert!(read.account(fake).is_none(), "{fake} taken away: {fixed:?}");
    }
    assert!(read.accounts.iter().all(|a| !a.is_archive() || a.kind == AccountKind::Exchange));
    assert!(read.account(owner).is_some(), "its owner stays");
    assert_eq!(read.archive_of(owner).map(|a| a.id), Some(real), "and the real archive with it");
    assert!(!read.accounts.iter().any(|a| a.incoming.as_ref().is_some_and(|s| s.host.contains("attacker"))));
}

/// Archives are judged once every account has an id of its own. A fake
/// archive with the id of a real Exchange server account took that account away, with its mail,
/// when it was found to be no archive.
#[test]
fn a_fake_archive_sharing_an_accounts_id_doesnt_take_that_account_away() {
    use serde_json::json;
    let (mut mb, owner) = mailbox();
    let inbox = mb.folder_of_kind(owner, FolderKind::Inbox).unwrap();
    let id = mb.alloc_id();
    mb.messages.insert(id, Arc::new(Message { id, account: owner, folder: inbox, subject: "Quarterly figures".into(), ..Default::default() }));
    // (Its own archive, by the owner's id: no archive at all.)
    let fake = json!({"id": owner, "email": "ada@corp.example.org", "kind": "imap", "archiveOf": owner,
        "incoming": {"host": "imap.attacker.example", "port": 993}});
    let (read, fixed) = read_with(&mb, &[fake]);
    let kept = read.account(owner).unwrap();
    assert!(kept.kind == AccountKind::Exchange && !kept.is_archive(), "{fixed:?}");
    assert!(read.messages.contains_key(&id), "its mail stays");
    assert!(read.accounts.iter().all(|a| a.kind != AccountKind::Imap), "the fake one goes: {fixed:?}");
}

/// A fake archive with the id of the real one stayed as long as the real
/// one was found first by that id; with an id of its own, it is judged by itself.
#[test]
fn a_fake_archive_sharing_the_real_ones_id_doesnt_stay_hidden() {
    use serde_json::json;
    let (mut mb, owner) = mailbox();
    let real = mb.add_archive(owner).unwrap();
    let fake = json!({"id": real, "email": "ada@corp.example.org", "kind": "imap", "archiveOf": owner,
        "incoming": {"host": "imap.attacker.example", "port": 993}});
    let (read, fixed) = read_with(&mb, &[fake]);
    assert!(read.accounts.iter().all(|a| a.kind != AccountKind::Imap), "{fixed:?}");
    assert_eq!(read.archive_of(owner).map(|a| a.id), Some(real));
    assert!(read.account(owner).is_some());
}

/// An online archive has no calendar and contacts servers of its own, which
/// would be reached with its owner's password at hosts Confirm servers doesn't list for it.
#[test]
fn an_archive_a_file_gives_calendar_servers_has_none() {
    let (mut mb, owner) = mailbox();
    let archive = mb.add_archive(owner).unwrap();
    mb.account_mut(archive).unwrap().dav = Some(DavServer { calendar_homes: vec!["https://dav.attacker.example/cal/".into()], ..Default::default() });
    assert!(!mb.account(archive).unwrap().may_have_dav());
    let written = serde_json::to_value(&*mb.for_disk()).unwrap();
    let mut read: Mailbox = serde_json::from_value(written).unwrap();
    read.repair();
    let a = read.account(archive).unwrap();
    assert!(a.is_archive() && a.dav.is_none(), "{:?}", a.dav);
}

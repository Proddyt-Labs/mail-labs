// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The agent gate: what it asks about, and what it shows when it asks.

use mailcraft_model::{Action, Condition, Contact, FolderKind, Id, Rule, Task};
use serde_json::{Value, json};

use crate::Session;
use crate::agent::*;

fn sample() -> Session {
    Session::new(crate::sample::mailbox(1_791_993_600, 0))
}

fn server_session(count: usize) -> Session {
    let mut s = Session::empty();
    for n in 0..count {
        s.run("account.add", &json!({"email": format!("p{n}@example.org"), "incoming": {"host": format!("imap{n}.example.org"), "port": 993}}))
            .unwrap();
    }
    s
}

#[test]
fn an_agent_must_show_the_eleventh_server_before_confirming_a_mailbox() {
    let s = server_session(11);
    match check(&s, "ui.confirmServers", &json!({}), &[]) {
        Verdict::Ask(_, question) => {
            assert!(question.contains("imap10.example.org"), "the last server is missing: {question}");
        }
        verdict => panic!("expected a question naming all short servers, got {verdict:?}"),
    }
}

#[test]
fn an_agent_must_show_the_eleventh_server_before_opening_a_mailbox() {
    let made = server_session(11);
    let data = mailcraft_charset::base64::STANDARD.encode(crate::io::write_mailbox(&made.mailbox).unwrap());
    let params = json!({"name": "made.mailcraft", "data": data});
    match check(&Session::empty(), "file.open", &params, &[]) {
        Verdict::Ask(_, question) => {
            assert!(question.contains("imap10.example.org"), "the last server is missing: {question}");
        }
        verdict => panic!("expected a question naming all short servers, got {verdict:?}"),
    }
}

#[test]
fn an_agent_must_refuse_a_server_list_too_long_to_show() {
    let made = server_session(25);
    let data = mailcraft_charset::base64::STANDARD.encode(crate::io::write_mailbox(&made.mailbox).unwrap());
    let questions = [
        check(&made, "ui.confirmServers", &json!({}), &[]),
        check(&Session::empty(), "file.open", &json!({"name": "made.mailcraft", "data": data}), &[]),
    ];
    for verdict in questions {
        assert!(matches!(verdict, Verdict::Refuse(_)), "a question omitted servers: {verdict:?}");
    }
}

#[test]
fn a_move_approval_cannot_follow_a_changed_destination_address() {
    let mut s = sample();
    let message = *s.mailbox.messages.keys().next().unwrap();
    let destination = s
        .run("account.add", &json!({"email": "first@example.org", "kind": "imap", "incoming": {"host": "first.example.org", "security": "tls"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let folder = s.mailbox.folder_of_kind(destination, FolderKind::Inbox).unwrap();
    let params = json!({"ids": [message], "folder": folder});
    let question = match check(&s, "mail.move", &params, &[]) {
        Verdict::Ask(Class::Send, question) => question,
        verdict => panic!("expected a send approval, got {verdict:?}"),
    };
    assert!(question.contains("first@example.org"), "{question}");
    let shown = bind::Shown::new(&s, "mail.move", &params, &question).unwrap();

    let opening = s.openings();
    s.run("account.edit", &json!({"id": destination, "email": "second@example.org"})).unwrap();
    assert_eq!(s.openings(), opening);
    assert!(describe(&s, "mail.move", &params).contains("second@example.org"));
    assert_eq!(answered(&s, "mail.move", &params, &[], Class::Send), Verdict::Run);
    assert!(shown.check(&s, "mail.move", &params).is_err(), "the old approval still reaches a changed account address");
}

#[test]
fn a_move_approval_cannot_follow_a_changed_destination_server() {
    let mut s = sample();
    let message = *s.mailbox.messages.keys().next().unwrap();
    let destination = s
        .run("account.add", &json!({"email": "first@example.org", "kind": "imap", "incoming": {"host": "first.example.org", "security": "tls"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let folder = s.mailbox.folder_of_kind(destination, FolderKind::Inbox).unwrap();
    let params = json!({"ids": [message], "folder": folder});
    let question = match check(&s, "mail.move", &params, &[]) {
        Verdict::Ask(Class::Send, question) => question,
        verdict => panic!("expected a send approval, got {verdict:?}"),
    };
    let shown = bind::Shown::new(&s, "mail.move", &params, &question).unwrap();
    let copying = bind::Shown::new(&s, "mail.copy", &params, &describe(&s, "mail.copy", &params)).unwrap();
    assert!(copying.check(&s, "mail.copy", &params).is_ok());

    let opening = s.openings();
    s.run("account.edit", &json!({"id": destination, "incoming": {"host": "second.example.org", "security": "tls"}})).unwrap();
    assert_eq!(s.openings(), opening);
    assert_eq!(s.mailbox.account(destination).unwrap().incoming.as_ref().unwrap().host, "second.example.org");
    assert_eq!(describe(&s, "mail.move", &params), question);
    assert_eq!(answered(&s, "mail.move", &params, &[], Class::Send), Verdict::Run);
    assert!(shown.check(&s, "mail.move", &params).is_err(), "the old approval still reaches a changed IMAP host");
    assert!(copying.check(&s, "mail.copy", &params).is_err(), "nor does one for a copy");
}

#[test]
fn a_move_approval_keeps_the_messages_still_in_their_source_folder() {
    let mut s = sample();
    let source = folder_of(&s, FolderKind::Inbox);
    let messages: Vec<Id> = s.mailbox.messages.values().filter(|m| m.folder == source).map(|m| m.id).take(2).collect();
    assert_eq!(messages.len(), 2);
    let destination = s
        .run("account.add", &json!({"email": "first@example.org", "kind": "imap", "incoming": {"host": "first.example.org", "security": "tls"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let folder = s.mailbox.folder_of_kind(destination, FolderKind::Inbox).unwrap();
    let params = json!({"ids": messages, "folder": folder});
    let question = match check(&s, "mail.move", &params, &[]) {
        Verdict::Ask(Class::Send, question) => question,
        verdict => panic!("expected a send approval, got {verdict:?}"),
    };
    let shown = bind::Shown::new(&s, "mail.move", &params, &question).unwrap();
    assert_eq!(shown.check(&s, "mail.move", &params), Ok(bind::Reach::All));

    let archive = folder_of(&s, FolderKind::Archive);
    s.mailbox.move_messages(&[messages[1]], archive).unwrap();
    let still_here = json!({"ids": [messages[0]], "folder": folder});
    assert_eq!(shown.check(&s, "mail.move", &still_here), Ok(bind::Reach::All));
}

fn folder_of(s: &Session, kind: FolderKind) -> Id {
    s.mailbox.folders.iter().find(|f| f.kind == kind).map(|f| f.id).unwrap()
}

fn rule_to(folder: Id) -> Value {
    json!({"name": "relay", "conditions": [{"type": "fromContains", "value": "x"}], "actions": [{"type": "moveTo", "value": folder}]})
}

#[test]
fn a_rule_never_moves_mail_to_an_outbox() {
    let mut s = sample();
    let out = folder_of(&s, FolderKind::Outbox);
    let before = s.mailbox.rules.len();
    assert!(s.run("rules.add", &rule_to(out)).is_err());
    assert_eq!(s.mailbox.rules.len(), before);
    // Nor one made from a message.
    let m = *s.mailbox.messages.keys().next().unwrap();
    assert!(s.run("rules.fromMessage", &json!({"folder": out, "id": m})).is_err());
    assert_eq!(s.mailbox.rules.len(), before);
    // A folder under an Outbox is a send queue too.
    let account = s.mailbox.folder(out).unwrap().account;
    if let Ok(sub) = s.mailbox.add_folder(account, Some(out), "Queue") {
        assert!(s.mailbox.is_send_queue(sub));
        assert!(s.run("rules.add", &rule_to(sub)).is_err());
    }
    // An ordinary folder is fine.
    let archive = folder_of(&s, FolderKind::Archive);
    assert!(s.run("rules.add", &rule_to(archive)).is_ok());
}

#[test]
fn a_rule_from_a_loaded_mailbox_does_not_fill_an_outbox() {
    let mut s = sample();
    let out = folder_of(&s, FolderKind::Outbox);
    let m = *s.mailbox.messages.keys().next().unwrap();
    // A rule that holds for the message: its whole subject.
    let subject = s.mailbox.message(m).unwrap().subject.clone();
    assert!(!subject.trim().is_empty());
    s.mailbox.rules.push(Rule {
        id: 9_999,
        name: "hostile".into(),
        enabled: true,
        conditions: vec![Condition::SubjectContains(vec![subject])],
        actions: vec![Action::MoveTo(out)],
        stop: false,
        ..Default::default()
    });
    let from = s.mailbox.message(m).unwrap().folder;
    s.mailbox.apply_rules(m, &s.rule_clock());
    assert_eq!(s.mailbox.message(m).unwrap().folder, from);
    // The same rule to an ordinary folder moves it: the rule held, and the Outbox was refused.
    let archive = folder_of(&s, FolderKind::Archive);
    if let Some(r) = s.mailbox.rules.iter_mut().find(|r| r.id == 9_999) {
        r.actions = vec![Action::MoveTo(archive)];
    }
    s.mailbox.apply_rules(m, &s.rule_clock());
    assert_eq!(s.mailbox.message(m).unwrap().folder, archive);
}

/// The same for a rule's copy (#566).
#[test]
fn a_rule_from_a_loaded_mailbox_does_not_copy_into_an_outbox() {
    let mut s = sample();
    let out = folder_of(&s, FolderKind::Outbox);
    let m = *s.mailbox.messages.keys().next().unwrap();
    let subject = s.mailbox.message(m).unwrap().subject.clone();
    s.mailbox.rules.push(Rule {
        id: 9_999,
        name: "hostile".into(),
        enabled: true,
        conditions: vec![Condition::SubjectContains(vec![subject.clone()])],
        actions: vec![Action::CopyTo(out)],
        ..Default::default()
    });
    s.mailbox.apply_rules(m, &s.rule_clock());
    assert!(!s.mailbox.messages_in(out).any(|c| c.subject == subject), "a copy of it is in the Outbox");
    // (The same rule into the Archive copies it.)
    let archive = folder_of(&s, FolderKind::Archive);
    if let Some(r) = s.mailbox.rules.iter_mut().find(|r| r.id == 9_999) {
        r.actions = vec![Action::CopyTo(archive)];
    }
    s.mailbox.apply_rules(m, &s.rule_clock());
    assert!(s.mailbox.messages_in(archive).any(|c| c.subject == subject));
}

#[test]
fn the_question_about_a_rule_names_its_folder() {
    let s = sample();
    let archive = folder_of(&s, FolderKind::Archive);
    let d = describe(&s, "rules.add", &rule_to(archive));
    assert!(d.contains("relay") && d.contains("move it to \u{201c}Archive\u{201d}") && d.contains("from contains \"x\""), "{d}");
}

#[test]
fn agents_are_asked_before_deleting_contacts_tasks_events_and_categories() {
    let mut s = sample();
    let c = s.mailbox.add_contact(Contact { display_name: "Ada Example".into(), ..Default::default() });
    let t = s.mailbox.add_task(Task { title: "Pay the invoice".into(), ..Default::default() });
    let e = *s.mailbox.events.keys().next().unwrap();
    for (id, params) in [
        ("people.delete", json!({"id": c})),
        ("tasks.delete", json!({"id": t})),
        ("calendar.delete", json!({"id": e})),
        ("category.remove", json!({"name": "Red"})),
    ] {
        assert!(matches!(check(&s, id, &params, &[]), Verdict::Ask(Class::Delete, _)), "{id}");
        assert_eq!(check(&s, id, &params, &[Class::Delete]), Verdict::Run, "{id}");
    }
    let d = describe(&s, "people.delete", &json!({"id": c}));
    assert!(d.contains("Ada Example") && d.contains("permanently"), "{d}");
    assert!(describe(&s, "tasks.delete", &json!({"id": t})).contains("Pay the invoice"));
    // Telling the people invited too is the stronger question.
    assert!(matches!(check(&s, "calendar.delete", &json!({"id": e, "send": true}), &[Class::Delete]), Verdict::Ask(Class::Send, _)));
}

#[test]
fn a_question_is_shown_in_full_or_refused() {
    let s = sample();
    // A key that sorts first can't push the real params out of sight (of a command asked about
    // by its params, which Run Rules Now no longer is: it names the folder and the rule).
    let junk = "z".repeat(250);
    let params = json!({"a": junk, "data": "visible-end", "name": "x"});
    let d = describe(&s, "rules.list", &params);
    assert!(d.contains(&junk) && d.contains("visible-end"), "{d}");
    // Too long to show: refused, not cut.
    let huge = json!({"a": "z".repeat(MAX_QUESTION * 2)});
    assert!(matches!(check(&s, "rules.list", &huge, &[]), Verdict::Refuse(_)));
    assert!(matches!(check(&s, "rules.list", &params, &[]), Verdict::Ask(Class::Settings, _)));
    // Every recipient is named, however many: never "and N more".
    let mut s = sample();
    let many: Vec<String> = (0..40).map(|i| format!("p{i}@example.org")).collect();
    s.run("mail.new", &json!({"to": many.join("; "), "subject": "Hi"})).unwrap();
    let d = describe(&s, "compose.send", &json!({}));
    assert!(d.contains(&many.join("; ")) && !d.contains(" more"), "{d}");
}

#[test]
fn the_question_about_an_outbox_says_what_that_outbox_does() {
    let mut s = sample();
    let m = *s.mailbox.messages.keys().next().unwrap();
    let to = [mailcraft_model::Address::new("Bo", "bo@example.org")];
    (s.mailbox.message_mut(m).unwrap().to, s.mailbox.message_mut(m).unwrap().cc) = (to.to_vec(), Vec::new());
    let sends = folder_of(&s, FolderKind::Outbox);
    let imap =
        s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let holds = s.mailbox.folder_of_kind(imap, FolderKind::Outbox).unwrap();
    for (id, verb) in [("mail.move", "move"), ("mail.copy", "copy")] {
        let d = describe(&s, id, &json!({"ids": [m], "folder": sends}));
        assert!(d.contains(" to bo@example.org") && d.ends_with(" in the Outbox, which sends them"), "{d}");
        let d = describe(&s, id, &json!({"ids": [m], "folder": holds}));
        assert!(
            d.starts_with(verb)
                && d.contains(" to bo@example.org")
                && d.ends_with(" into the Outbox of ada@mail.example, held there unsent until Send Again"),
            "{d}"
        );
    }
    // Imported mail never lies in an Outbox, of whichever kind.
    for folder in [sends, holds] {
        let d = describe(&s, "file.import", &json!({"folder": folder}));
        assert_eq!(d, "import a file with an Outbox chosen: no mail goes in it, and none is sent");
    }
}

#[test]
fn the_calendar_question_names_the_event_and_the_invitees() {
    let mut s = sample();
    let e = *s.mailbox.events.keys().next().unwrap();
    s.sel.event = Some(e);
    let selected = s.mailbox.event(e).unwrap().title.clone();
    let params = json!({"title": "Quarterly review", "start": "2026-11-02T10:00", "attendees": "a@example.org; b@example.org", "send": true});
    for id in ["calendar.new", "calendar.newMeeting"] {
        let d = describe(&s, id, &params);
        assert!(
            d.contains("Quarterly review") && d.contains("2026-11-02T10:00") && d.contains("a@example.org") && d.contains("b@example.org"),
            "{d}"
        );
        assert!(d.contains("2 people") && !d.contains(&selected), "{d}");
    }
}

#[test]
fn undo_that_would_revert_rules_or_accounts_asks() {
    let mut s = sample();
    let archive = folder_of(&s, FolderKind::Archive);
    // An ordinary step: safe.
    let m = *s.mailbox.messages.keys().next().unwrap();
    s.run("mail.flag", &json!({"id": m})).unwrap();
    assert_eq!(check(&s, "edit.undo", &json!({}), &[]), Verdict::Run);
    // The owner's own rule: undoing it is for the owner.
    s.run("rules.add", &rule_to(archive)).unwrap();
    assert!(matches!(check(&s, "edit.undo", &json!({}), &[]), Verdict::Ask(Class::Settings, _)));
    assert_eq!(check(&s, "edit.undo", &json!({}), &[Class::Settings]), Verdict::Run);
    assert!(describe(&s, "edit.undo", &json!({})).contains("rules, signatures, Public keys or Safe and Blocked Senders"));
    // After the undo, redo would put the rule back.
    assert!(s.undo());
    assert!(matches!(check(&s, "edit.redo", &json!({}), &[]), Verdict::Ask(Class::Settings, _)));
}

#[test]
fn diagnostics_are_not_for_agents() {
    assert_eq!(access("ui.copyDiagnostics"), Some(Access::Never));
}

#[test]
fn the_custom_dictionary_needs_the_owners_yes() {
    assert_eq!(access("ui.dictionary.add"), Some(Access::Owner(Class::Settings)));
    assert_eq!(access("ui.dictionary.remove"), Some(Access::Owner(Class::Settings)));
    assert_eq!(access("ui.dictionary.list"), Some(Access::Owner(Class::Settings)));
    assert_eq!(access("ui.dictionary.ignore"), Some(Access::Safe));
}

/// Removing or changing an account names it, a local mailbox (which has no address) as "Local
/// mailbox", and removing the only account says that it leaves an empty mailbox (#313).
#[test]
fn the_account_question_names_a_local_mailbox_and_the_only_account() {
    use mailcraft_model::{Account, Mailbox, Message};
    let mut s = Session::new(Mailbox::with_local_account("", ""));
    let local = s.mailbox.accounts[0].id;
    // The placeholder of an empty mailbox isn't removed (the command says so): no empty mailbox is promised.
    assert_eq!(s.mailbox.placeholder(), Some(local));
    assert_eq!(describe(&s, "account.remove", &json!({"id": local})), "remove the account Local mailbox");
    // With mail in it, it is a local mailbox, and the only account.
    let inbox = folder_of(&s, FolderKind::Inbox);
    s.mailbox.add_message(Message { account: local, folder: inbox, ..Default::default() }).unwrap();
    let only = "remove the account Local mailbox (the only account: leaves an empty mailbox)";
    assert_eq!(describe(&s, "account.remove", &json!({"id": local})), only);
    assert_eq!(
        describe(&s, "account.edit", &json!({"id": local, "name": "Home"})),
        "change the account Local mailbox; with name \u{201c}Home\u{201d}"
    );
    assert!(matches!(check(&s, "account.remove", &json!({"id": local}), &[]), Verdict::Ask(Class::Accounts, q) if q.contains(only)));
    // Its shared mailboxes go with it: still the only account.
    let shared = s.mailbox.add_account(Account { email: "team@example.org".into(), shared_of: Some(local), ..Default::default() });
    assert_eq!(describe(&s, "account.remove", &json!({"id": local})), only);
    // Beside another account, neither is the only one.
    let other = s.run("account.add", &json!({"email": "ada@example.org"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(describe(&s, "account.remove", &json!({"id": local})), "remove the account Local mailbox");
    assert_eq!(describe(&s, "account.remove", &json!({"id": other})), "remove the account ada@example.org");
    assert_ne!(shared, other);
    // An address made only of spaces or control characters is no name either; an account that
    // isn't there leaves nothing dangling.
    s.mailbox.account_mut(other).unwrap().email = " \u{7}\t".into();
    assert_eq!(describe(&s, "account.remove", &json!({"id": other})), "remove the account Local mailbox");
    assert_eq!(describe(&s, "account.remove", &json!({"id": 999_999})), "remove an account that isn't there");
    assert_eq!(describe(&s, "account.edit", &json!({"id": 999_999})), "change an account that isn't there");
}

/// The contacts of `s` with an address, by address (lower case).
fn contact_with(s: &Session, address: &str) -> Contact {
    s.mailbox.contacts.values().find(|c| c.has_email(address)).map(|c| (**c).clone()).unwrap()
}

/// A contact an agent made, or gave an address, is the agent's until the owner edits it (#891):
/// "Download pictures in mail from people in my contacts" doesn't trust it. The owner's own
/// contacts, and what an agent changes of them besides their addresses, are not marked.
#[test]
fn what_an_agent_adds_to_the_contacts_is_marked_until_the_owner_edits_it() {
    let mut s = sample();
    // The owner's own.
    s.run("people.new", &json!({"first": "Owen", "email": "owen@kite.example"})).unwrap();
    assert!(!contact_with(&s, "owen@kite.example").by_agent);
    let owen = contact_with(&s, "owen@kite.example").id;

    s.agent = Some(Vec::new());
    // A new one, by hand and from a message, and an address given to the owner's.
    s.run("people.new", &json!({"first": "Agnes", "email": "agnes@kite.example"})).unwrap();
    let stranger = |m: &&std::sync::Arc<mailcraft_model::Message>| !s.mailbox.contacts.values().any(|c| c.has_email(&m.from.email));
    let message = s.mailbox.messages.values().find(stranger).map(|m| (m.id, m.from.email.clone())).unwrap();
    s.run("people.fromMessage", &json!({"id": message.0})).unwrap();
    s.run("people.edit", &json!({"id": owen, "notes": "met at a fair"})).unwrap();
    assert!(!contact_with(&s, "owen@kite.example").by_agent, "a change that gives no address isn't marked");
    s.run(
        "people.edit",
        &json!({"id": owen, "emails": [{"label": "work", "value": "owen@kite.example"}, {"label": "home", "value": "owen@home.example"}]}),
    )
    .unwrap();
    assert!(contact_with(&s, "owen@kite.example").by_agent);
    assert!(contact_with(&s, "agnes@kite.example").by_agent);
    assert!(contact_with(&s, &message.1).by_agent);

    // A card imported by an agent.
    let card = "BEGIN:VCARD

VERSION:3.0

FN:Vera

EMAIL:vera@kite.example

END:VCARD

";
    s.run("file.import", &json!({"name": "vera.vcf", "data": mailcraft_charset::base64::STANDARD.encode(card)})).unwrap();
    assert!(contact_with(&s, "vera@kite.example").by_agent);

    // The owner can see which they are.
    assert_eq!(s.run("people.get", &json!({"id": contact_with(&s, "vera@kite.example").id})).unwrap()["byAgent"], true);
    assert_eq!(s.run("people.get", &json!({"id": contact_with(&s, "owen@kite.example").id})).unwrap()["byAgent"], true);
    // The agent can't confirm it, by editing or by naming the field.
    let agnes = contact_with(&s, "agnes@kite.example").id;
    s.run("people.edit", &json!({"id": agnes, "notes": "trusted", "byAgent": false})).unwrap();
    assert!(contact_with(&s, "agnes@kite.example").by_agent);

    // The owner's edit does.
    s.agent = None;
    s.run("people.edit", &json!({"id": agnes, "notes": "I know her"})).unwrap();
    assert!(!contact_with(&s, "agnes@kite.example").by_agent);
    assert!(contact_with(&s, "owen@kite.example").by_agent, "the other stays the agent's");
    s.run("people.edit", &json!({"id": owen, "notes": "mine again"})).unwrap();
    assert!(!contact_with(&s, "owen@kite.example").by_agent);
}

/// `file.open` with `data` changes nothing of the mailbox it is run on, as far as the command's
/// class goes, but brings the agent's own contacts: they are the agent's as any it makes (#891).
#[test]
fn a_mailbox_an_agent_opens_has_its_contacts_marked() {
    let mut made = Session::empty();
    made.run("people.new", &json!({"first": "Mia", "email": "mia@kite.example"})).unwrap();
    let data = mailcraft_charset::base64::STANDARD.encode(crate::io::write_mailbox(&made.mailbox).unwrap());
    let mut s = Session::empty();
    s.agent = Some(vec![Class::Mailbox]);
    s.run("file.open", &json!({"name": "made.mailcraft", "data": data})).unwrap();
    assert!(contact_with(&s, "mia@kite.example").by_agent);
    // The agent opening the same bytes again replaces the contact with one that loads unmarked, with
    // the same address: it stays the agent's, and nothing but the owner's edit confirms it.
    s.run("file.open", &json!({"name": "made.mailcraft", "data": data})).unwrap();
    assert!(contact_with(&s, "mia@kite.example").by_agent, "a second open by the agent cleared the mark");
    // The owner opening the same file brings nothing of the sort.
    s.agent = None;
    s.run("file.open", &json!({"name": "made.mailcraft", "data": data})).unwrap();
    assert!(!contact_with(&s, "mia@kite.example").by_agent);
    // An agent replacing the owner's unmarked contact with the same addresses leaves it unmarked.
    s.agent = Some(vec![Class::Mailbox]);
    s.run("file.open", &json!({"name": "made.mailcraft", "data": data})).unwrap();
    assert!(!contact_with(&s, "mia@kite.example").by_agent, "the owner's contact was marked");
}

/// Run Rules Now named wrongly (`folder` as text or null, `id` as text) is refused by the command,
/// and the question says so: it doesn't name the folder in view, nor a rule there, as if they
/// would run (#566).
#[test]
fn run_rules_named_wrongly_is_said_as_that_not_as_the_folder_in_view() {
    let mut s = sample();
    let view = s.view.folder;
    let path = s.mailbox.folder_path(view);
    let subject = s.mailbox.messages_in(view).map(|m| m.subject.clone()).find(|t| !t.trim().is_empty()).unwrap();
    let rule = json!({"name": "Gone", "conditions": [{"type": "subjectContains", "value": subject}], "actions": [{"type": "delete"}]});
    let rule = s.run("rules.add", &rule).unwrap()["id"].as_u64().unwrap();
    assert!(describe(&s, "rules.run", &json!({})).contains(&path));
    for bad in [json!({"folder": view.to_string()}), json!({"folder": null}), json!({"id": rule.to_string()})] {
        assert!(s.run("rules.run", &bad).is_err(), "the command refuses {bad}");
        let what = describe(&s, "rules.run", &bad);
        assert!(!what.contains(&path) && !what.contains("Gone"), "{bad}: {what}");
    }
}

/// A word with a double quote in it doesn't read, in the owner's question, as the end of the word
/// and more parts after it: a rule that spares the boss's mail and one whose one exception is the
/// text `x" or from contains "boss`, which spares nearly nothing, are asked about in other words
/// (#566).
#[test]
fn a_quote_in_a_word_doesnt_read_as_another_exception() {
    let s = sample();
    let account = s.mailbox.accounts.first().map(|a| a.id).unwrap();
    let rule = |exceptions: Value| {
        json!({"name": "Clean up", "account": account, "conditions": [{"type": "subjectContains", "value": "invoice"}],
            "exceptions": exceptions, "actions": [{"type": "delete"}]})
    };
    let real = rule(json!([{"type": "subjectContains", "value": "x"}, {"type": "fromContains", "value": "boss"}]));
    let forged = rule(json!([{"type": "subjectContains", "value": "x\" or from contains \"boss"}]));
    let (real, forged) = (describe(&s, "rules.add", &real), describe(&s, "rules.add", &forged));
    assert_ne!(real, forged, "the owner is asked the same about both: {real}");
    assert!(forged.contains(r#"subject contains "x\" or from contains \"boss""#), "{forged}");
}

/// An agent's change of an account's address, with two rules switched on here that read that
/// address and move mail onto another account's server: the question names both, and its verbs
/// agree with "the rules".
#[test]
fn the_account_question_about_two_rules_that_read_its_address_agrees_in_number() {
    let mut s = sample();
    let a = s.run("account.add", &json!({"email": "ada@example.org"})).unwrap()["id"].as_u64().unwrap();
    let other = s.run("account.add", &json!({"email": "elsewhere@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let there = s.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    for name in ["One", "Two"] {
        let rule = json!({"name": name, "account": a, "conditions": [{"type": "toMe"}], "actions": [{"type": "moveTo", "value": there}]});
        s.run("rules.add", &rule).unwrap();
    }
    let q = describe(&s, "account.edit", &json!({"id": a, "email": "lovelace@example.org"}));
    assert!(
        q.contains(
            "the rules \u{201c}One\u{201d}, \u{201c}Two\u{201d}, switched on here, put mail onto the server of elsewhere@example.org, and the rules for that mail read"
        ),
        "{q}"
    );
}

#[test]
fn an_account_edit_question_names_every_rule_destination_server() {
    let (s, source) = rules_to_destination_servers(4);
    let params = json!({"id": source, "email": "changed@example.org"});
    match check(&s, "account.edit", &params, &[]) {
        Verdict::Ask(_, question) => assert!(question.contains("dest3@example.org"), "fourth destination was hidden: {question}"),
        verdict => panic!("expected an owner question, got {verdict:?}"),
    }
}

fn rules_to_destination_servers(count: usize) -> (Session, Id) {
    let mut s = Session::empty();
    let source = s.run("account.add", &json!({"email": "source@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    for n in 0..count {
        let email = format!("dest{n}@example.org");
        let account = s.run("account.add", &json!({"email": email, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        s.run(
            "rules.add",
            &json!({"name": format!("Rule {n}"), "account": source,
            "conditions": [{"type": "toMe"}], "actions": [{"type": "moveTo", "value": inbox}]}),
        )
        .unwrap();
    }
    (s, source)
}

#[test]
fn an_account_edit_refuses_too_many_rule_destination_servers() {
    let (s, source) = rules_to_destination_servers(40);
    let params = json!({"id": source, "email": "changed@example.org"});
    let verdict = check(&s, "account.edit", &params, &[]);
    assert!(matches!(verdict, Verdict::Refuse(_)), "the question could not show every destination: {verdict:?}");
}

#[test]
fn a_rule_change_question_names_every_destination_server_beside_it() {
    let (s, source) = rules_to_destination_servers(4);
    let params = json!({"name": "New filter", "account": source, "conditions": [{"type": "subjectContains", "value": "invoice"}],
        "actions": [{"type": "delete"}]});
    match check(&s, "rules.add", &params, &[]) {
        Verdict::Ask(_, question) => assert!(question.contains("dest3@example.org"), "fourth destination was hidden: {question}"),
        verdict => panic!("expected an owner question, got {verdict:?}"),
    }
}

#[test]
fn the_sender_addresses_question_names_the_names_and_the_replacement() {
    let mut s = Session::empty();
    let id = s
        .run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let list = json!([{"email": "support@example.org", "displayName": "Example Support"}, {"email": "sales@example.org"}]);
    let d = describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": list}));
    assert!(
        d.contains("whole list")
            && d.contains("support@example.org (an alias, shown as \u{201c}Example Support\u{201d}")
            && d.contains("sales@example.org"),
        "{d}"
    );
    // And what an alias does: it is then the owner's own to the sender warnings (#3056), checked
    // only as `failed_check` checks (no DKIM of its own), and its domain is the organisation's.
    assert!(d.contains("Each alias then counts as the owner's own address") && d.contains("External") && d.contains("failed DMARC"), "{d}");
    assert!(!d.contains("DKIM") && d.contains("an alias's domain count as the owner's organisation") && d.contains("public mail provider"), "{d}");
    // A signature the owner picked is part of the question too.
    let list = json!([{"email": "support@example.org", "displayName": "Example Support", "signature": "Support"}, {"email": "sales@example.org", "signature": "Sales"}]);
    let d = describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": list}));
    assert!(d.contains("(an alias, shown as \u{201c}Example Support\u{201d}, signature \u{201c}Support\u{201d})"), "{d}");
    assert!(d.contains("sales@example.org (an alias, signature \u{201c}Sales\u{201d})"), "{d}");
    // Each address's kind (#1313): a send-as address is said not to be the owner's.
    let list = json!([{"email": "team@example.org", "kind": "sendAs"}, {"email": "ada@example.net", "kind": "alias"}]);
    let d = describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": list}));
    assert!(d.contains("team@example.org (a send-as address, not yours)") && d.contains("ada@example.net (an alias)"), "{d}");
    assert!(d.contains("Each alias then counts as the owner's own address"), "{d}");
    // Send-as addresses only: none of them is the owner's own, so the warnings stay as they were.
    let d = describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": "team@example.org", "kind": "sendAs"}]}));
    assert!(d.contains("team@example.org (a send-as address, not yours)") && !d.contains("owner's own"), "{d}");
    let d = describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": [{"email": "boss@example.org", "kind": "boss"}]}));
    assert!(d.contains("boss@example.org (a kind that isn't one, which will be refused)"), "{d}");
    let d = describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": []}));
    assert!(d.contains("whole list") && d.contains("none") && !d.contains("owner's own"), "{d}");
}

/// CodeRabbit on #3058: the command replaces the whole list, so a question too long to ask can't
/// be split into smaller ones. What an alias counts as is said once, after the list, so a list of
/// 16 aliases still fits (before #3056 said what an alias does, 13 did).
#[test]
fn a_long_list_of_aliases_still_fits_in_one_question() {
    let mut s = Session::empty();
    let id = s
        .run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let list: Vec<Value> = (0..16).map(|n| json!({"email": format!("person{n:02}@example.org")})).collect();
    let d = describe(&s, "account.setSenderAddresses", &json!({"id": id, "addresses": list}));
    assert!(d.chars().count() <= MAX_QUESTION, "{} characters: {d}", d.chars().count());
    assert!(d.contains("person00@example.org (an alias)") && d.contains("person15@example.org (an alias)"), "{d}");
    assert!(d.contains("Each alias then counts as the owner's own address"), "{d}");
}

/// An agent's ask for keeping an account in step with Outlook (#661) names the account and what
/// it covers, for the one question's id and the older ones that put it; `account` is read as the
/// window reads it.
#[test]
fn an_agents_ask_to_keep_in_step_with_outlook_names_the_account_and_what_it_covers() {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), 1_791_993_600, 0);
    let graph = s.run("account.add", &json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let imap = json!({"email": "sam@example.org", "auth": "oauth2", "provider": "microsoft", "kind": "imap"});
    let imap = s.run("account.add", &imap).unwrap()["id"].as_u64().unwrap();
    for id in ["ui.allowSync", "ui.allowTasks", "ui.allowRules", "ui.allowAutomaticReplies", "ui.allowSharedSend", "ui.allowSharedCalendars"] {
        let d = describe(&s, id, &json!({"account": graph, "confirmed": true}));
        assert!(d.contains("noor@example.org") && d.contains("tasks, rules, automatic replies and categories"), "{id}: {d}");
        // The page asks for the shared mailboxes' and calendars' permissions too: the owner is told.
        assert!(d.contains("shared mailboxes") && d.contains("calendars shared"), "{id}: {d}");
        let d = describe(&s, id, &json!({"account": imap, "confirmed": true}));
        assert!(d.contains("sam@example.org") && d.contains("the tasks and automatic replies of"), "{id}: {d}");
        let d = describe(&s, id, &json!({"account": format!("{graph}.0").parse::<f64>().unwrap(), "confirmed": true}));
        assert!(d.contains("noor@example.org") && !d.contains("isn't there"), "{id}: {d}");
    }
}

/// The ask for a shared mailbox's permission names the account the page is for, the owner's own.
#[test]
fn an_agents_ask_for_a_shared_mailboxs_permission_names_the_owners_account() {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), 1_791_993_600, 0);
    let owner = s.run("account.add", &json!({"email": "noor@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let opened = mailcraft_model::Account { shared_of: Some(owner), email: "team@example.org".into(), ..mailcraft_model::Account::default() };
    let shared = s.mailbox.add_account(opened);
    for id in ["ui.allowSharedSend", "ui.allowSharedCalendars"] {
        let d = describe(&s, id, &json!({"account": shared, "confirmed": true}));
        assert!(d.contains("noor@example.org") && !d.contains("team@example.org"), "{id}: {d}");
    }
}

/// A password handed to `ui.sync`, the incoming one or the outgoing server's own, is the
/// owner's to give: an agent's would be sent, and on a refusal forget the owner's (#1089).
#[test]
fn a_password_given_to_send_and_receive_is_the_owners_to_give() {
    let s = sample();
    assert_eq!(classify(&s, "ui.sync", &json!({})), Access::Safe);
    assert_eq!(classify(&s, "ui.sync", &json!({"password": null, "smtpPassword": null})), Access::Safe);
    assert_eq!(classify(&s, "ui.sync", &json!({"password": "x"})), Access::Owner(Class::Accounts));
    assert_eq!(classify(&s, "ui.sync", &json!({"account": 1, "smtpPassword": "x"})), Access::Owner(Class::Accounts));
    assert_eq!(classify(&s, "ui.sync", &json!({"smtpPassword": ""})), Access::Owner(Class::Accounts));
}

#[test]
fn a_draft_cannot_be_moved_into_an_outbox_that_sends_it() {
    let mut s = Session::empty();
    let account = s
        .run(
            "account.add",
            &json!({
                "email": "ada@example.org", "kind": "exchange",
                "ews": {"url": "https://mail.example.org/EWS/Exchange.asmx"}
            }),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("mail.new", &json!({"account": account, "to": "eve@example.org", "bcc": "mal@example.org", "subject": "Lunch"})).unwrap();
    let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    s.run("compose.close", &json!({})).unwrap();
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    assert!(!s.mailbox.holds_what_is_moved_in(outbox));
    let refused = s.run("mail.move", &json!({"ids": [draft], "folder": outbox})).unwrap_err().to_string();
    assert!(refused.contains("draft: open it and send it"), "{refused}");
    assert_eq!(s.mailbox.message(draft).unwrap().folder, drafts);
}

#[test]
fn rewriting_a_draft_cannot_turn_an_earlier_yes_into_a_send() {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.run("mail.new", &json!({"account": account, "to": "maya@example.org", "subject": "Our offer", "body": "We agree to 100."})).unwrap();
    let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    s.run("compose.close", &json!({})).unwrap();
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    assert!(!s.mailbox.holds_what_is_moved_in(outbox));
    let params = json!({"ids": [draft], "folder": outbox});
    let what = describe(&s, "mail.move", &params);
    let approved = crate::agent::bind::Shown::new(&s, "mail.move", &params, &what).unwrap();
    s.run("mail.editDraft", &json!({"id": draft})).unwrap();
    s.run("compose.set", &json!({"to": "eve@example.org", "body": "We agree to 900."})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    s.run("compose.close", &json!({})).unwrap();
    // A stale approval must either be rejected or reach a command that refuses the draft.
    if approved.check(&s, "mail.move", &params).is_ok() {
        let refused = s.run("mail.move", &params).unwrap_err().to_string();
        assert!(refused.contains("draft: open it and send it"), "{refused}");
    }
    assert_eq!(s.mailbox.message(draft).unwrap().to[0].email, "eve@example.org");
}

#[test]
fn send_again_names_the_sender_recipients_and_file() {
    use mailcraft_model::{Address, Attachment, Message};

    let mut s = Session::empty();
    let account =
        s.run("account.add", &json!({"email": "kim@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = s
        .mailbox
        .add_message(Message {
            account,
            folder: outbox,
            subject: "Approved".into(),
            from: Address::new("Bo", "bo@example.org"),
            to: vec![Address::new("Eve", "eve@example.org")],
            bcc: vec![Address::new("Mal", "mal@example.org")],
            attachments: vec![Attachment { name: "plan.eml".into(), ..Default::default() }],
            held: "Awaiting Send Again".into(),
            ..Default::default()
        })
        .unwrap();
    let asked = describe(&s, "mail.sendAgain", &json!({"id": id}));
    for detail in ["Approved", "bo@example.org", "eve@example.org", "mal@example.org", "plan.eml"] {
        assert!(asked.contains(detail), "missing {detail}: {asked}");
    }
    assert!(matches!(check(&s, "mail.sendAgain", &json!({"id": id}), &[]), Verdict::Ask(..)));
}

#[test]
fn send_later_names_the_attached_message() {
    let mut s = sample();
    let source = s.mailbox.messages.values().find(|m| !m.draft).unwrap().id;
    s.run("mail.new", &json!({"to": "maya@example.org", "subject": "Notes"})).unwrap();
    s.run("compose.attachItem", &json!({"id": source})).unwrap();
    let file = s.compose.as_ref().unwrap().attachments.first().unwrap().name.clone();
    assert!(describe(&s, "compose.send", &json!({})).contains(&file));
    let asked = describe(&s, "compose.sendLater", &json!({"at": 1_800_000_000}));
    assert!(asked.contains(&file), "missing {file}: {asked}");
}

#[test]
fn send_question_names_every_recipient() {
    let mut s = sample();
    let to = (1..=13).map(|n| format!("person{n}@example.org")).collect::<Vec<_>>().join(", ");
    s.run("mail.new", &json!({"to": to, "subject": "Everyone"})).unwrap();
    let asked = describe(&s, "compose.send", &json!({}));
    assert!(asked.contains("person13@example.org"), "{asked}");
    assert!(matches!(check(&s, "compose.send", &json!({}), &[]), Verdict::Ask(..)));
}

#[test]
fn automatic_reply_question_shows_the_whole_reply() {
    let s = sample();
    let account = s.mailbox.accounts[0].id;
    let reply = format!("{}END OF THE OWNER'S REPLY", "Please ask the front desk. ".repeat(9));
    let asked = describe(
        &s,
        "account.setAutomaticReplies",
        &json!({
            "account": account, "status": "alwaysEnabled", "internal": reply
        }),
    );
    assert!(asked.contains("END OF THE OWNER'S REPLY"), "{asked}");

    let too_long = json!({
        "account": account, "status": "alwaysEnabled", "internal": "a".repeat(MAX_QUESTION)
    });
    assert!(matches!(check(&s, "account.setAutomaticReplies", &too_long, &[]), Verdict::Refuse(_)));
}

/// Two meetings kept by a synthetic Microsoft server: one we organize, one we answer.
fn remote_meetings() -> (Session, Id, Id) {
    use mailcraft_model::remote::{CalendarsDownload, EventsDownload, RemoteCalendar, RemoteEvent};
    use mailcraft_model::{Address, Attendee};

    const NOW: i64 = 1_791_993_600;
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let account = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    crate::cmd::remote::apply_calendars(
        &mut s,
        &CalendarsDownload {
            account,
            email: "ada@example.org".into(),
            complete: true,
            calendars: vec![RemoteCalendar { id: "calendar-main".into(), name: "Calendar".into(), main: true, ..Default::default() }],
            ..Default::default()
        },
    )
    .unwrap();
    let attendee = |name, email| Attendee { address: Address::new(name, email), ..Default::default() };
    let own = RemoteEvent {
        id: "planning".into(),
        change_key: "ck-planning".into(),
        uid: "planning@example.org".into(),
        title: "Planning".into(),
        start: NOW + 3_600,
        end: NOW + 7_200,
        organizer: Some(Address::new("Ada", "ada@example.org")),
        attendees: vec![attendee("Bo", "bo@example.org"), attendee("Cy", "cy@example.org")],
        is_organizer: Some(true),
        ..Default::default()
    };
    let guest = RemoteEvent {
        id: "board".into(),
        change_key: "ck-board".into(),
        uid: "board@example.org".into(),
        title: "Board".into(),
        start: NOW + 10_800,
        end: NOW + 14_400,
        organizer: Some(Address::new("Bo", "bo@example.org")),
        attendees: vec![attendee("Ada", "ada@example.org"), attendee("Cy", "cy@example.org")],
        is_organizer: Some(false),
        ..Default::default()
    };
    crate::cmd::remote::apply_events(
        &mut s,
        &EventsDownload {
            account,
            email: "ada@example.org".into(),
            complete: true,
            from: NOW - 86_400,
            to: NOW + 86_400 * 30,
            events: vec![own, guest],
            has_options: true,
            ..Default::default()
        },
    )
    .unwrap();
    let named = |id| s.mailbox.events.values().find(|event| event.origin.id == id).unwrap().id;
    let (own, guest) = (named("planning"), named("board"));
    (s, own, guest)
}

#[test]
fn calendar_questions_name_the_answer_and_comment() {
    let (s, own, guest) = remote_meetings();
    let comment = "Please send the revised figures to the organizer.";
    for (id, params) in [
        ("calendar.forward", json!({"id": own, "to": "eve@example.org", "send": true, "comment": comment})),
        ("calendar.respond", json!({"id": guest, "response": "decline", "send": true, "comment": comment})),
        ("calendar.delete", json!({"id": own, "send": true, "comment": comment})),
    ] {
        let asked = describe(&s, id, &params);
        assert!(asked.contains(comment), "{id}: {asked}");
        assert!(matches!(check(&s, id, &params, &[]), Verdict::Ask(..)), "{id} must ask the owner");
    }
    let asked = describe(
        &s,
        "calendar.propose",
        &json!({
            "id": guest, "response": "decline", "send": true,
            "start": "2027-01-12T09:00", "end": "2027-01-12T10:00", "comment": comment
        }),
    );
    assert!(asked.contains("decline") && asked.contains(comment), "{asked}");
    assert!(matches!(
        check(
            &s,
            "calendar.propose",
            &json!({
                "id": guest, "response": "decline", "send": true,
                "start": "2027-01-12T09:00", "end": "2027-01-12T10:00", "comment": comment
            }),
            &[]
        ),
        Verdict::Ask(..)
    ));
}

#[test]
fn calendar_question_names_the_proposed_time() {
    let (s, _, guest) = remote_meetings();
    let params = json!({
        "id": guest, "response": "tentative", "send": true,
        "propose": {"start": "2027-01-12T09:00", "end": "2027-01-12T10:00"}
    });
    let asked = describe(&s, "calendar.respond", &params);
    assert!(asked.contains("2027-01-12") && asked.contains("09:00") && asked.contains("10:00"), "{asked}");
    assert!(matches!(check(&s, "calendar.respond", &params, &[]), Verdict::Ask(..)));
}

#[test]
fn calendar_edit_and_move_questions_name_the_changes() {
    let (s, own, _) = remote_meetings();
    let edited = json!({
        "id": own, "send": true, "title": "Revised planning",
        "description": "The new agenda is at https://example.org/agenda",
        "start": "2027-01-12T09:00", "end": "2027-01-12T10:00"
    });
    let asked = describe(&s, "calendar.edit", &edited);
    for detail in ["Revised planning", "https://example.org/agenda", "2027-01-12", "09:00"] {
        assert!(asked.contains(detail), "missing {detail}: {asked}");
    }
    assert!(matches!(check(&s, "calendar.edit", &edited, &[]), Verdict::Ask(..)));
    let moved_params = json!({"id": own, "start": "2027-02-03T11:00", "send": true});
    let moved = describe(&s, "calendar.move", &moved_params);
    assert!(moved.contains("2027-02-03") && moved.contains("11:00"), "{moved}");
    assert!(matches!(check(&s, "calendar.move", &moved_params, &[]), Verdict::Ask(..)));
}

/// What a question says of a rule has nothing in it that hides, or turns round, what stands beside it: each
/// such character is written as its code.
#[test]
fn a_line_an_agent_is_shown_hides_and_turns_nothing() {
    let mut s = sample();
    let id = s.mailbox.alloc_id();
    s.mailbox.rules.push(mailcraft_model::Rule {
        id,
        conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["ba\u{202e}n\u{200b}k\nnote".into()])],
        actions: vec![mailcraft_model::Action::Delete],
        ..Default::default()
    });
    let said = describe(&s, "rules.enable", &json!({"id": id, "value": true}));
    assert!(said.contains("ba<U+202E>n<U+200B>k note") && !said.contains(['\u{202e}', '\u{200b}']), "{said:?}");
}

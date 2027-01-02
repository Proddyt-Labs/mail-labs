// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Create Rule… (#2257): the New rule offering a message's sender, its subject and the address it
//! was sent to as conditions to tick, none ticked; the rule made of the ticked ones; and the
//! entry on a message's right-click menu that opens it.

use egui::PointerButton;
use egui_kittest::kittest::Queryable as _;
use mailcraft_model::{Address, Message};

use super::*;
use crate::dialogs::Dialog;
use crate::forms::Form;
use crate::people_view::testing;

fn account(s: &mut Session, email: &str) -> Id {
    s.run("account.add", &json!({"email": email})).unwrap()["id"].as_u64().unwrap()
}

fn offered(f: &RulesForm) -> Vec<(bool, When, &str)> {
    f.offers.iter().map(|o| (o.ticked, o.cond.kind, o.cond.text.as_str())).collect()
}

#[test]
fn create_rule_offers_the_sender_the_subject_and_my_address_none_ticked() {
    let mut s = Session::empty();
    let me = account(&mut s, "me@example.org");
    let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
    let m = s
        .mailbox
        .add_message(Message {
            folder: inbox,
            account: me,
            from: Address::new("Alice", "alice@example.org"),
            to: vec![Address::new("Team", "team@example.org")],
            // The account's own address, in Cc and in other letters: the one it came to.
            cc: vec![Address::new("Me", "ME@example.org")],
            subject: "Re: AW: Quarterly report".into(),
            ..Default::default()
        })
        .unwrap();
    let mut f = RulesForm::new(&s, &json!({"message": m}));
    assert!(f.open);
    assert_eq!(f.account, me);
    assert_eq!(
        offered(&f),
        [(false, When::Person, "alice@example.org"), (false, When::Subject, "Quarterly report"), (false, When::SentTo, "ME@example.org")]
    );
    assert_eq!(f.offers[0].shown, "From Alice <alice@example.org>");
    assert_eq!(f.offers[2].shown, "Sent to ME@example.org");
    // Nothing ticked: there is nothing to look for yet, and no row of the builder's own.
    assert!(f.conds.is_empty());
    assert_eq!(f.lacks(), Some("A rule needs a name, and something to look for."));
    // The mail already in the folder is offered too, not ticked.
    assert_eq!(f.run_in.as_ref().map(|r| r.0), Some(inbox));
    assert!(!f.then_run);

    // The sender and the subject ticked: the rule looks for both, and is named after them.
    f.offers[0].ticked = true;
    f.offers[1].ticked = true;
    f.name = f.offered_name();
    assert_eq!(f.name, "Alice, Quarterly report");
    assert_eq!(f.lacks(), None);
    let (command, params) = f.command();
    assert_eq!(command, "rules.add");
    let archive = s.mailbox.folder_of_kind(me, FolderKind::Archive).unwrap();
    assert_eq!(
        params["conditions"],
        json!([{"type": "from", "value": "alice@example.org"}, {"type": "subjectContains", "value": "Quarterly report"}])
    );
    assert_eq!(params["actions"], json!([{"type": "moveTo", "value": archive}]));
    assert_eq!(params["account"], json!(me));
    let id = s.run(command, &params).unwrap()["id"].as_u64().unwrap();
    // It is the message's rule: run over its folder, it moves it.
    let matched = s.run("rules.run", &json!({"folder": inbox, "id": id})).unwrap()["matched"].as_u64();
    assert_eq!(matched, Some(1));
    assert_eq!(s.mailbox.message(m).map(|m| m.folder), Some(archive));
}

/// A condition of the builder's own comes after the ticked ones; a subject edited in its field is
/// looked for as edited.
#[test]
fn a_condition_added_by_hand_joins_the_ticked_ones() {
    let mut s = Session::empty();
    let me = account(&mut s, "me@example.org");
    let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
    let from = Address::new("", "billing@shop.example");
    let m = s.mailbox.add_message(Message { folder: inbox, account: me, from, subject: "Invoice 4711".into(), ..Default::default() }).unwrap();
    let mut f = RulesForm::new(&s, &json!({"message": m}));
    // No recipients: nothing offered for Sent to; a sender without a name is shown by address.
    assert_eq!(offered(&f), [(false, When::Person, "billing@shop.example"), (false, When::Subject, "Invoice 4711")]);
    assert_eq!(f.offers[0].shown, "From billing@shop.example");
    f.offers[1].ticked = true;
    f.offers[1].cond.text = "Invoice".into();
    f.conds.push(Cond { kind: When::Attachment, ..Default::default() });
    f.name = f.offered_name();
    assert_eq!(f.name, "Invoice");
    assert_eq!(f.command().1["conditions"], json!([{"type": "subjectContains", "value": "Invoice"}, {"type": "hasAttachment"}]));
}

/// The address it was sent to is the first in To when the account's own isn't among the
/// recipients (a list's mail, a Bcc); a subject with a semicolon is looked for whole, and one
/// longer than a word can be by its start; a sender with no address isn't offered.
#[test]
fn what_is_offered_for_unusual_messages() {
    let mut s = Session::empty();
    let me = account(&mut s, "me@example.org");
    let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
    let long = format!("Fwd: a; b {}", "x".repeat(300));
    let m = s
        .mailbox
        .add_message(Message {
            folder: inbox,
            account: me,
            from: Address::new("Nobody", ""),
            to: vec![Address::new("List", "list@lists.example"), Address::new("Other", "other@example.org")],
            subject: long,
            ..Default::default()
        })
        .unwrap();
    let mut f = RulesForm::new(&s, &json!({"message": m}));
    let subject: String = format!("a; b {}", "x".repeat(300)).chars().take(MAX_WORD).collect();
    assert_eq!(offered(&f), [(false, When::Subject, subject.as_str()), (false, When::SentTo, "list@lists.example")]);
    f.offers[0].ticked = true;
    f.name = f.offered_name();
    assert_eq!(f.name.chars().count(), mailcraft_model::MAX_NAME);
    assert_eq!(f.lacks(), None);
    // One text, the semicolon in it too.
    assert_eq!(f.command().1["conditions"], json!([{"type": "subjectContains", "value": subject}]));
    assert!(s.run("rules.add", &f.command().1).is_ok());
}

/// A message that isn't there opens the plain Rules dialog: nothing offered, nothing filled in.
#[test]
fn a_message_that_is_not_there_offers_nothing() {
    let mut s = Session::empty();
    account(&mut s, "me@example.org");
    let f = RulesForm::new(&s, &json!({"message": 999_999}));
    assert!(f.offers.is_empty());
    assert_eq!(f.conds.len(), 1);
    assert!(f.run_in.is_none());
}

/// The ticks and the subject as edited name the rule until the owner writes a name of their own,
/// even one the ticks would give (#2447 review).
#[test]
fn the_offers_name_the_rule_until_the_owner_names_it() {
    let mut s = Session::empty();
    let me = account(&mut s, "me@example.org");
    let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
    let from = Address::new("Alice", "alice@example.org");
    let m = s.mailbox.add_message(Message { folder: inbox, account: me, from, subject: "Invoice 4711".into(), ..Default::default() }).unwrap();
    let mut f = RulesForm::new(&s, &json!({"message": m}));
    assert!(f.offers_name);
    f.offers[1].ticked = true;
    f.name_from_offers();
    assert_eq!(f.name, "Invoice 4711");
    // The subject edited: the name follows it.
    f.offers[1].cond.text = "Invoice".into();
    f.name_from_offers();
    assert_eq!(f.name, "Invoice");
    // The owner writes a name, even the one the ticks give: it stays theirs.
    f.offers_name = false;
    f.name = "Alice".into();
    f.offers[0].ticked = true;
    f.offers[1].ticked = false;
    f.name_from_offers();
    assert_eq!(f.name, "Alice");
    f.offers[1].ticked = true;
    f.name_from_offers();
    assert_eq!(f.name, "Alice");
}

/// Starting a new rule over drops what the message offered.
#[test]
fn a_new_rule_forgets_the_offers() {
    let mut s = Session::empty();
    let me = account(&mut s, "me@example.org");
    let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
    let from = Address::new("Alice", "alice@example.org");
    let m = s.mailbox.add_message(Message { folder: inbox, account: me, from, subject: "Hi".into(), ..Default::default() }).unwrap();
    let mut f = RulesForm::new(&s, &json!({"message": m}));
    f.offers[0].ticked = true;
    f.reset();
    assert!(f.offers.is_empty() && !f.offers_name);
    assert_eq!(f.conds, vec![Cond::default()]);
    assert_eq!(f.command().1["conditions"], json!([{"type": "fromContains", "value": []}]));
}

/// The message's right-click menu: Rules › Create Rule… opens the New rule offering the clicked
/// message's sender; ticking it names the rule after the sender, and Add Rule makes it.
#[test]
fn the_right_click_menu_creates_a_rule_from_the_message() {
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    w.run_steps(3);
    let rows = w.state_mut().session.rows();
    let mb = &w.state().session.mailbox;
    let clicked = rows
        .iter()
        .map(|r| r.id)
        .find(|id| mb.message(*id).is_some_and(|m| !m.draft && by_address(m.from.email.trim()) && !m.from.name.trim().is_empty()))
        .unwrap();
    let (sender, name) = {
        let m = w.state().session.mailbox.message(clicked).unwrap();
        (m.from.email.trim().to_string(), m.from.display().to_string())
    };
    let pos = w.state().hit.rect("message", clicked).unwrap().center();
    testing::click(&mut w, pos, PointerButton::Secondary, 1);
    // (The ribbon's Rules is drawn first; the menu's comes after it.)
    w.query_all_by_label("Rules").last().unwrap().click();
    w.run_steps(3);
    w.get_by_label("Create Rule…").click();
    w.run_steps(6);
    let shown = {
        let Some(Dialog::Form(Form::Rules(f))) = &w.state().dialog else { panic!("the Rules dialog is open") };
        let first = f.offers.first().unwrap();
        assert_eq!((first.ticked, first.cond.kind, first.cond.text.as_str()), (false, When::Person, sender.as_str()));
        assert!(f.name.is_empty());
        first.shown.clone()
    };
    w.get_by_label(&shown).click();
    w.run_steps(4);
    let rules = w.state().session.mailbox.rules.len();
    {
        let Some(Dialog::Form(Form::Rules(f))) = &w.state().dialog else { panic!("the Rules dialog is open") };
        assert!(f.offers.first().unwrap().ticked);
        assert_eq!(f.name, name);
    }
    w.get_by_label("Add Rule").click();
    w.run_steps(4);
    let mb = &w.state().session.mailbox;
    assert_eq!(mb.rules.len(), rules + 1);
    let made = mb.rules.iter().max_by_key(|r| r.id).unwrap();
    assert_eq!(made.name, name);
    assert_eq!(made.conditions, vec![mailcraft_model::Condition::From(vec![sender])]);
}

/// A ticked subject with a semicolon stays one text when the owner edits it: never split into words
/// each looked for alone (#2447 review).
#[test]
fn an_edited_subject_stays_one_text() {
    let mut s = Session::empty();
    let me = account(&mut s, "me@example.org");
    let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
    let from = Address::new("Alice", "alice@example.org");
    let m = s.mailbox.add_message(Message { folder: inbox, account: me, from, subject: "Budget; Q1".into(), ..Default::default() }).unwrap();
    let mut f = RulesForm::new(&s, &json!({"message": m}));
    f.offers[1].ticked = true;
    assert_eq!(f.command().1["conditions"], json!([{"type": "subjectContains", "value": "Budget; Q1"}]));
    for edited in ["Budget; Q1 ", "Budget; Q1 report"] {
        f.offers[1].cond.text = edited.into();
        assert_eq!(f.command().1["conditions"], json!([{"type": "subjectContains", "value": edited.trim()}]), "{edited:?}");
    }
    // Emptied, it looks for nothing, and the rule says it needs something to look for.
    f.offers[1].cond.text = "  ".into();
    assert!(f.lacks().is_some());
}

/// An id written as a whole number with a point (`12.0`) opens the dialog with the message's
/// offers, as `12` does; one that is none is still refused (#2447 review).
#[test]
fn a_message_id_written_with_a_point_offers_the_message() {
    let mut app = crate::MailApp::new(Session::at(mailcraft_engine::sample::mailbox(1_791_000_000, 0), 1_791_000_000, 0), crate::Services::default());
    app.autosave = false;
    let m = app.session.mailbox.messages.values().find(|m| !m.draft && by_address(m.from.email.trim())).map(|m| m.id).unwrap();
    app.execute("ui.dialog", json!({"name": "rules", "message": m as f64})).unwrap();
    let Some(Dialog::Form(Form::Rules(f))) = &app.dialog else { panic!("the Rules dialog is open") };
    assert!(!f.offers.is_empty(), "the message's values are offered");
    assert!(app.execute("ui.dialog", json!({"name": "rules", "message": 12.5})).is_err());
    assert!(app.execute("ui.dialog", json!({"name": "rules", "message": 0})).is_err());
}

/// CodeRabbit on #2447: a quoted address with a semicolon in it, as the sender and as the address
/// it was sent to, is offered whole: ticked, the rule looks for it as one address.
#[test]
fn a_quoted_address_with_a_semicolon_is_offered_whole() {
    let mut s = Session::empty();
    let me = account(&mut s, "me@example.org");
    let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
    let (from, to) = ("\"a;b\"@example.org", "\"c;d\"@example.org");
    let m = s
        .mailbox
        .add_message(Message {
            folder: inbox,
            account: me,
            from: Address::new("", from),
            to: vec![Address::new("", to)],
            subject: "Hello".into(),
            ..Default::default()
        })
        .unwrap();
    let mut f = RulesForm::new(&s, &json!({"message": m}));
    assert_eq!(offered(&f), [(false, When::Person, from), (false, When::Subject, "Hello"), (false, When::SentTo, to)]);
    f.offers[0].ticked = true;
    f.offers[2].ticked = true;
    f.name = f.offered_name();
    assert_eq!(f.lacks(), None);
    assert_eq!(f.command().1["conditions"], json!([{"type": "from", "value": from}, {"type": "sentTo", "value": to}]));
    assert!(s.run("rules.add", &f.command().1).is_ok());
}

/// CodeRabbit on #2447: Create Rule… on an online archive's message offers its owner's rule,
/// whose the archive's are, as Always Move does (#2276).
#[test]
fn create_rule_on_an_archives_message_is_its_owners_rule() {
    use mailcraft_model::{Account, AccountKind, EwsServer};
    let mut s = Session::empty();
    let ews = Some(EwsServer { url: "https://mail.example.org/EWS/Exchange.asmx".into(), ..Default::default() });
    let me = s.mailbox.add_account(Account {
        name: "Work".into(),
        email: "me@example.org".into(),
        kind: AccountKind::Exchange,
        ews,
        ..Default::default()
    });
    let archive = s.mailbox.add_archive(me).unwrap();
    let year = s.mailbox.add_folder(archive, None, "2019").unwrap();
    let from = Address::new("Alice", "alice@example.org");
    let m = s.mailbox.add_message(Message { folder: year, account: archive, from, subject: "Old news".into(), ..Default::default() }).unwrap();
    let f = RulesForm::new(&s, &json!({"message": m}));
    assert_eq!(f.account, me);
    assert_eq!(offered(&f)[0], (false, When::Person, "alice@example.org"));
}

/// #454: a rule made from a message is named by its sender as names are shown, one line without
/// what shows nothing, and by the address when the name shows nothing: in Create Rule… and in
/// Always Move, which names it as `rules.fromMessage` does. The address it looks for is whole.
#[test]
fn a_rule_is_named_by_its_sender_as_names_are_shown() {
    for (name, offer, named) in
        [("Dana\nLevi\u{200b}", "From Dana Levi <dana@example.org>", "Dana Levi"), ("\u{200b}\u{202e}", "From dana@example.org", "dana@example.org")]
    {
        let mut s = Session::empty();
        let me = account(&mut s, "me@example.org");
        let inbox = s.mailbox.folder_of_kind(me, FolderKind::Inbox).unwrap();
        let archive = s.mailbox.folder_of_kind(me, FolderKind::Archive).unwrap();
        let from = Address { name: name.into(), email: "dana@example.org".into() };
        let m = s.mailbox.add_message(Message { folder: inbox, account: me, from, ..Default::default() }).unwrap();
        let mut f = RulesForm::new(&s, &json!({"message": m}));
        assert_eq!(f.offers[0].shown, offer);
        assert_eq!(f.offers[0].cond.text, "dana@example.org");
        f.offers[0].ticked = true;
        f.name_from_offers();
        assert_eq!(f.name, named);
        let f = RulesForm::new(&s, &json!({"folder": archive, "id": m}));
        assert_eq!(f.name, format!("{named} to Archive"));
        let id = s.run("rules.fromMessage", &json!({"id": m, "folder": archive})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(s.mailbox.rules.iter().find(|r| r.id == id).unwrap().name, f.name);
    }
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Categories and the forwarded mark of an IMAP account, both ways, as the server's keywords: the
//! engine's request and answer with `mailcraft_net::sync` in between, against the in-process fake
//! server.
#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{answer_categories, apply_sync, sync_request, unpushed};
use mailcraft_model::{Id, Mailbox};
use serde_json::{Value, json};

const PASSWORD: &str = "hunter2";
const ANY: &str = "\\Seen \\Flagged \\Answered \\*";

fn message(uid: u32, flags: &str, subject: &str, header: &str) -> FakeMessage {
    let body = format!(
        "From: Bob <bob@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: {subject}\r\nDate: Tue, 01 Jul 2003 10:52:37 +0200\r\n\
         Message-ID: <{}@example.org>\r\n{header}\r\nThe body of {subject}.\r\n",
        subject.to_lowercase()
    );
    FakeMessage::new(uid, flags, body)
}

struct Rig {
    imap: FakeImap,
    s: Session,
    account: Id,
    /// What the last run had to tell.
    told: Vec<String>,
}

impl Rig {
    /// An account whose server says it keeps `permanent` with a message.
    fn new(permanent: &str) -> Rig {
        let imap = Rig::server(Some(permanent));
        let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
        let account = Rig::account(&mut s, &imap, "ada@example.org");
        let mut r = Rig { imap, s, account, told: Vec::new() };
        r.sync();
        r
    }

    fn account(s: &mut Session, imap: &FakeImap, email: &str) -> Id {
        let id = Rig::unasked(s, imap, email);
        answer_categories(s, id, true).unwrap();
        id
    }

    /// An account whose owner hasn't said whether its categories go to its server.
    fn unasked(s: &mut Session, imap: &FakeImap, email: &str) -> Id {
        let server = json!({"host": "127.0.0.1", "port": imap.port, "security": "none"});
        let params = json!({"email": email, "username": "ada@example.org", "incoming": server, "outgoing": server});
        s.run("account.add", &params).unwrap()["id"].as_u64().unwrap()
    }

    fn server(permanent: Option<&str>) -> FakeImap {
        Fake::imap(ImapWorld {
            user: "ada@example.org".into(),
            password: PASSWORD.into(),
            can_move: true,
            uidplus: true,
            permanent_flags: permanent.map(str::to_string),
            small_keywords: true,
            mailboxes: vec![
                FakeMailbox::new("INBOX", "\\HasNoChildren", 11, vec![message(1, "\\Seen", "One", ""), message(2, "", "Two", "Keywords: Sale\r\n")]),
                FakeMailbox::new("Archive", "\\HasNoChildren \\Archive", 21, Vec::new()),
                FakeMailbox::new("Drafts", "\\HasNoChildren \\Drafts", 31, vec![message(1, "\\Seen \\Draft $forwarded", "Draft", "")]),
                FakeMailbox::new("Trash", "\\HasNoChildren \\Trash", 41, Vec::new()),
            ],
            ..Default::default()
        })
    }

    fn run(&mut self, id: &str, params: Value) {
        self.s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    }

    fn sync(&mut self) -> Value {
        self.sync_of(self.account)
    }

    fn sync_of(&mut self, account: Id) -> Value {
        let mut request = sync_request(&self.s, account).unwrap();
        request.password = PASSWORD.into();
        // (The answer crosses as JSON too, from a host that isn't this process.)
        let result = mailcraft_net::sync(&request);
        let result = serde_json::from_value(serde_json::to_value(&result).unwrap()).unwrap();
        let applied = apply_sync(&mut self.s, result).unwrap();
        self.told = serde_json::from_value(applied["errors"].clone()).unwrap_or_default();
        assert!(self.s.mailbox.clone().repair().is_empty(), "{:?}", self.s.mailbox.clone().repair());
        applied
    }

    fn id(&self, subject: &str) -> Id {
        self.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap()
    }

    fn categorize(&mut self, subject: &str, category: &str, on: bool) {
        let id = self.id(subject);
        self.run("mail.categorize", json!({"id": id, "category": category, "value": on}));
    }

    fn categories(&self, subject: &str) -> Vec<String> {
        self.s.mailbox.message(self.id(subject)).unwrap().categories.clone()
    }

    fn there(&self, raw: &str, uid: u32) -> String {
        self.imap.world().mailbox(raw).messages.iter().find(|m| m.uid == uid).unwrap().flags.clone()
    }

    fn set_there(&self, raw: &str, uid: u32, flags: &str) {
        self.imap.world().mailbox(raw).messages.iter_mut().find(|m| m.uid == uid).unwrap().flags = flags.into();
    }

    fn sent(&self, text: &str) -> usize {
        self.imap.world().sent(text)
    }
}

#[test]
fn a_category_goes_up_and_only_the_difference_is_sent() {
    let mut r = Rig::new(ANY);
    r.set_there("INBOX", 1, "\\Seen $label1 other");
    r.categorize("One", "Project Red", true);
    assert_eq!(unpushed(&r.s, r.account), 1);
    r.sync();
    assert_eq!(r.there("INBOX", 1), "\\Seen $label1 other project&20red");
    // The capitals are the list's, whatever the server made of them; the other program's comes down.
    assert_eq!(r.categories("One"), ["Project Red", "other"]);
    assert_eq!((unpushed(&r.s, r.account), r.told.len()), (0, 0));

    r.categorize("One", "Project Red", false);
    r.sync();
    assert_eq!(r.there("INBOX", 1), "\\Seen $label1 other");
    assert_eq!(r.categories("One"), ["other"]);
    let stores = r.sent("UID STORE");
    assert_eq!(r.sync()["updated"], 0);
    assert_eq!((stores, r.sent("UID STORE")), (2, 2));
}

#[test]
fn what_another_program_changes_comes_down_and_a_change_waiting_here_wins() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.categorize("One", "Home", true);
    r.sync();
    // There: Home goes, Later comes. Here, not sent yet: Work goes, Red comes.
    r.set_there("INBOX", 1, "\\Seen work later junk $mdnsent");
    r.categorize("One", "Work", false);
    r.categorize("One", "Red", true);
    r.sync();
    assert_eq!(r.categories("One"), ["Red", "later"]);
    assert_eq!(r.there("INBOX", 1), "\\Seen later junk $mdnsent red");
}

#[test]
fn a_new_message_has_the_categories_its_server_has() {
    let mut r = Rig::new(ANY);
    r.run("category.set", json!({"name": "Caf\u{e9}", "color": "#ff0000"}));
    let hostile = format!("caf&c3&a9 a&0d&0ab &ff {} $junk", "x".repeat(200));
    r.imap.world().mailbox("INBOX").messages.push(message(3, &hostile, "Three", "Keywords: Work\r\n"));
    r.sync();
    assert_eq!(r.categories("Three"), ["Work", "Caf\u{e9}", "a  b", "&ff"]);
    // Not even one of the list is sent for the sender, who wrote it into the message.
    r.categorize("One", "Work", true);
    r.sync();
    assert!(!r.there("INBOX", 3).contains("work"));
    // The owner's own hand is another matter.
    r.categorize("Three", "Work", true);
    r.sync();
    assert!(r.there("INBOX", 3).contains("work"));
}

#[test]
fn a_server_that_keeps_no_keywords_is_sent_none_and_the_owner_is_told_once() {
    for permanent in ["", "\\Seen \\Flagged"] {
        let mut r = Rig::new(permanent);
        r.categorize("One", "Work", true);
        r.sync();
        assert_eq!((r.sent("UID STORE"), r.categories("One")), (0, vec!["Work".to_string()]));
        assert!(r.told.len() == 1 && r.told[0].contains("Inbox") && r.told[0].contains("this computer"), "{:?}", r.told);
        assert!(r.told[0].contains("didn't keep every category"), "{:?}", r.told);
        r.categorize("Two", "Work", true);
        r.sync();
        assert_eq!((r.told.len(), unpushed(&r.s, r.account), r.categories("One").len()), (0, 0, 1));
        // The marks it does keep still go.
        let two = r.id("Two");
        r.run("mail.markRead", json!({"id": two}));
        r.sync();
        assert_eq!(r.there("INBOX", 2), "\\Seen");
    }
}

#[test]
fn a_category_the_server_drops_or_refuses_is_not_lost() {
    let mut r = Rig::new(ANY);
    r.imap.world().drops = vec!["dropped".into()];
    r.imap.world().refuse = vec!["(Refused)".into()];
    for name in ["Dropped", "Refused", "Good"] {
        r.categorize("One", name, true);
    }
    r.sync();
    assert_eq!(r.there("INBOX", 1), "\\Seen good");
    assert_eq!((r.told.len(), unpushed(&r.s, r.account)), (1, 0));
    r.sync();
    assert_eq!(r.categories("One"), ["Dropped", "Refused", "Good"]);
}

#[test]
fn a_server_that_does_not_say_what_it_keeps_is_asked_to() {
    let mut r = Rig::new(ANY);
    r.imap.world().permanent_flags = None;
    r.imap.world().drops = vec!["dropped".into()];
    r.categorize("One", "Work", true);
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.told.len()), ("\\Seen work".to_string(), 0));
    r.categorize("One", "Dropped", true);
    r.sync();
    assert_eq!((r.categories("One").len(), r.told.len(), unpushed(&r.s, r.account)), (2, 1, 0));
}

#[test]
fn a_removal_the_server_refuses_is_not_said_to_stay_on_this_computer() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.sync();
    r.imap.world().refuse = vec!["-FLAGS.SILENT (".into()];
    r.categorize("One", "Work", false);
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One").len(), r.told.clone()), ("\\Seen work".to_string(), 0, Vec::new()));
    // An addition refused later is said all the same.
    r.imap.world().refuse = vec!["(Home)".into()];
    r.categorize("One", "Home", true);
    r.sync();
    assert_eq!(r.told.len(), 1);
}

#[test]
fn a_server_with_no_room_for_another_keyword_is_asked_once_however_it_says_so() {
    for code in ["LIMIT", "limit"] {
        let mut r = Rig::new(ANY);
        r.imap.world().refuse_code = code.into();
        r.imap.world().refuse = vec!["(Work)".into()];
        r.categorize("One", "Work", true);
        r.sync();
        assert_eq!((r.told.len(), unpushed(&r.s, r.account)), (1, 0), "{code}: {:?}", r.told);
    }
}

#[test]
fn a_yes_that_could_not_be_checked_loses_nothing() {
    let mut r = Rig::new(ANY);
    // More marks than are read of a message: whether the category is among them isn't known.
    r.set_there("INBOX", 1, &(0..70).map(|n| format!("$m{n} ")).collect::<String>());
    r.sync();
    r.imap.world().drops = vec!["work".into()];
    r.categorize("One", "Work", true);
    r.sync();
    assert_eq!((r.categories("One"), unpushed(&r.s, r.account)), (vec!["Work".to_string()], 0));
    r.set_there("INBOX", 1, "\\Seen");
    r.sync();
    r.sync();
    assert_eq!((r.categories("One"), unpushed(&r.s, r.account), r.told.len()), (vec!["Work".to_string()], 0, 1));
}

#[test]
fn a_server_that_says_nothing_of_the_flags_says_nothing_of_the_categories() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.sync();
    // Not that they are gone.
    let two = r.id("Two");
    r.run("mail.flag", json!({"id": two}));
    r.imap.world().no_flags = true;
    r.sync();
    assert_eq!(r.categories("One"), ["Work"]);
    // Nor that one was taken off: it is asked for again until that is seen.
    r.categorize("One", "Work", false);
    r.sync();
    assert_eq!((r.categories("One").len(), unpushed(&r.s, r.account)), (0, 1));
    r.imap.world().no_flags = false;
    r.set_there("INBOX", 1, "\\Seen work");
    r.sync();
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One").len(), unpushed(&r.s, r.account)), ("\\Seen".to_string(), 0, 0));
    // Nor that one was put on: it is sent again when a later list is without it.
    r.imap.world().no_flags = true;
    r.imap.world().drops = vec!["home".into()];
    r.categorize("One", "Home", true);
    r.sync();
    (r.imap.world().no_flags, r.imap.world().drops) = (false, Vec::new());
    r.run("mail.clearFlag", json!({"id": two}));
    r.sync();
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One")), ("\\Seen home".to_string(), vec!["Home".to_string()]));
}

#[test]
fn a_category_undone_after_its_answer_was_lost_is_taken_off_there() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.imap.world().hang_up_on = Some("+FLAGS.SILENT (Work)".into());
    r.sync();
    // The server did it all the same.
    r.set_there("INBOX", 1, "\\Seen work");
    r.imap.world().hang_up_on = None;
    r.run("edit.undo", json!({}));
    r.sync();
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One").len(), unpushed(&r.s, r.account)), ("\\Seen".to_string(), 0, 0));
    // And when it didn't, it is sent again.
    r.imap.world().hang_up_on = Some("+FLAGS.SILENT (Home)".into());
    r.categorize("One", "Home", true);
    r.sync();
    r.imap.world().hang_up_on = None;
    r.set_there("INBOX", 1, "");
    r.sync();
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One")), ("home".to_string(), vec!["Home".to_string()]));
}

#[test]
fn a_category_only_written_another_way_is_written_back_by_an_undo() {
    let mut r = Rig::new(ANY);
    r.run("category.set", json!({"name": "Work", "color": "#ff0000"}));
    r.categorize("One", "Work", true);
    r.sync();
    r.run("category.rename", json!({"from": "Work", "to": "WORK"}));
    assert_eq!(r.categories("One"), ["WORK"]);
    r.run("edit.undo", json!({}));
    assert_eq!((r.categories("One"), unpushed(&r.s, r.account)), (vec!["Work".to_string()], 0));
}

#[test]
fn what_a_folder_was_told_of_outlives_an_undo_of_something_else() {
    let mut r = Rig::new("\\Seen \\Flagged");
    let inbox = r.s.mailbox.message(r.id("One")).unwrap().folder;
    r.categorize("One", "Work", true);
    let archive = r.s.mailbox.folder_of_kind(r.account, mailcraft_model::FolderKind::Archive).unwrap();
    for folder in [inbox, archive] {
        let on = r.s.mailbox.folder(folder).unwrap().favorite;
        r.run("folder.favorite", json!({"id": folder, "value": !on}));
    }
    r.sync();
    assert_eq!(r.told.len() + usize::from(r.s.mailbox.folder(inbox).unwrap().categories_stay), 2);
    r.run("edit.undo", json!({}));
    r.run("edit.undo", json!({}));
    assert!(r.s.mailbox.folder(inbox).unwrap().categories_stay);
}

#[test]
fn a_long_list_of_marks_met_again_sends_no_category_again() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.sync();
    let one = r.id("One");
    r.run("mail.markUnread", json!({"id": one}));
    {
        let mut world = r.imap.world();
        let inbox = world.mailbox("INBOX");
        inbox.uid_validity = 12;
        inbox.messages.iter_mut().for_each(|m| m.uid += 50);
    }
    let marks = (0..70).map(|n| format!("$m{n} ")).collect::<String>();
    r.set_there("INBOX", 51, &format!("\\Seen {marks}work"));
    r.sync();
    r.sync();
    assert_eq!((r.categories("One"), r.sent("(Work)")), (vec!["Work".to_string()], 1));
}

#[test]
fn a_draft_saved_again_keeps_its_forwarded_mark() {
    let mut r = Rig::new(ANY);
    let draft = r.id("Draft");
    assert!(r.s.mailbox.message(draft).unwrap().forwarded);
    r.run("mail.editDraft", json!({"id": draft}));
    r.run("compose.set", json!({"body": "Another text."}));
    r.run("compose.saveDraft", json!({}));
    r.sync();
    assert!(r.there("Drafts", 1).contains("$forwarded") && r.sent("UID STORE") == 0);
}

#[test]
fn undo_before_it_was_sent_sends_nothing_for_the_sender() {
    let mut r = Rig::new(ANY);
    r.run("category.set", json!({"name": "Sale", "color": "#ff0000"}));
    // Given by hand to a message that came with it, and taken off one: both undone.
    for on in [true, false] {
        r.categorize("Two", "Sale", on);
        assert_eq!(unpushed(&r.s, r.account), usize::from(on));
        r.run("edit.undo", json!({}));
        r.sync();
        assert_eq!((r.categories("Two"), r.there("INBOX", 2)), (vec!["Sale".to_string()], String::new()), "{on}");
    }
    r.categorize("Two", "Sale", true);
    r.run("edit.undo", json!({}));
    r.run("edit.redo", json!({}));
    r.sync();
    assert_eq!(r.there("INBOX", 2), "sale");
}

#[test]
fn in_another_account_the_owners_categories_go_up_and_the_senders_do_not() {
    let mut r = Rig::new(ANY);
    r.run("category.set", json!({"name": "Sale", "color": "#ff0000"}));
    let other = Rig::server(Some(ANY));
    other.world().mailbox("INBOX").messages.clear();
    let account = Rig::account(&mut r.s, &other, "ada@example.net");
    r.sync_of(account);
    r.categorize("One", "Work", true);
    r.sync();
    let (one, two) = (r.id("One"), r.id("Two"));
    let to = r.s.mailbox.folders.iter().find(|f| f.account == account && f.remote == "Archive").unwrap().id;
    r.run("mail.copy", json!({"id": one, "folder": to}));
    r.run("mail.move", json!({"id": two, "folder": to}));
    for _ in 0..3 {
        r.sync_of(account);
        r.sync();
    }
    let mut there: Vec<String> = other.world().mailbox("Archive").messages.iter().map(|m| m.flags.clone()).collect();
    there.sort();
    assert_eq!(there, ["", "\\Seen work"]);
    let here = |subject: &str| r.s.mailbox.messages.values().filter(|m| m.subject == subject).map(|m| m.categories.join(" ")).collect::<Vec<_>>();
    assert_eq!((here("One"), here("Two")), (vec!["Work".to_string(); 2], vec!["Sale".to_string()]));
}

#[test]
fn a_category_goes_with_a_message_moved_before_it_was_sent() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    let one = r.id("One");
    r.run("mail.archive", json!({"id": one}));
    r.sync();
    r.sync();
    let there = r.imap.world().mailbox("Archive").messages.iter().map(|m| m.flags.clone()).collect::<Vec<_>>();
    assert_eq!((there, r.categories("One")), (vec!["\\Seen work".to_string()], vec!["Work".to_string()]));
    assert_eq!(unpushed(&r.s, r.account), 0);
}

#[test]
fn a_category_changed_here_survives_the_server_numbering_its_mail_anew() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    {
        let mut world = r.imap.world();
        let inbox = world.mailbox("INBOX");
        inbox.uid_validity = 12;
        inbox.messages.iter_mut().for_each(|m| m.uid += 50);
    }
    r.sync();
    r.sync();
    assert_eq!((r.categories("One"), r.there("INBOX", 51)), (vec!["Work".to_string()], "\\Seen work".to_string()));
}

#[test]
fn undo_takes_back_what_went_up_and_nothing_the_server_added() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.sync();
    r.set_there("INBOX", 1, "\\Seen work later");
    r.sync();
    r.run("edit.undo", json!({}));
    assert_eq!(r.categories("One"), ["later"]);
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One")), ("\\Seen later".to_string(), vec!["later".to_string()]));
    r.run("edit.redo", json!({}));
    r.sync();
    assert_eq!(r.there("INBOX", 1), "\\Seen later work");
    // An undo of something else leaves the categories alone.
    let one = r.id("One");
    r.run("mail.pin", json!({"id": one}));
    r.set_there("INBOX", 1, "\\Seen work");
    r.sync();
    r.run("edit.undo", json!({}));
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One")), ("\\Seen work".to_string(), vec!["Work".to_string()]));
}

#[test]
fn the_forwarded_mark_goes_both_ways() {
    let mut r = Rig::new(ANY);
    let (one, two) = (r.id("One"), r.id("Two"));
    r.s.mailbox.message_mut(one).unwrap().forwarded = true;
    r.set_there("INBOX", 2, "$Forwarded");
    r.sync();
    assert_eq!(r.there("INBOX", 1), "\\Seen $forwarded");
    assert!(r.s.mailbox.message(two).unwrap().forwarded && r.categories("Two") == ["Sale"]);
    r.set_there("INBOX", 2, "");
    r.sync();
    assert!(!r.s.mailbox.message(two).unwrap().forwarded);
}

#[test]
fn what_the_server_said_is_kept_in_the_mailbox_file() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.sync();
    let one = r.id("One");
    let kept: Mailbox = serde_json::from_value(serde_json::to_value(&r.s.mailbox).unwrap()).unwrap();
    assert_eq!(kept.message(one).unwrap().keywords.words, r.s.mailbox.message(one).unwrap().keywords.words);
    assert!(!kept.message(one).unwrap().keywords.is_empty());
}

#[test]
fn a_category_of_the_senders_renamed_here_is_still_not_sent() {
    let mut r = Rig::new(ANY);
    r.run("category.set", json!({"name": "Sale", "color": "#ff0000"}));
    r.run("category.rename", json!({"from": "Sale", "to": "Offers"}));
    assert_eq!(r.categories("Two"), ["Offers"]);
    r.sync();
    assert_eq!((r.there("INBOX", 2), unpushed(&r.s, r.account)), (String::new(), 0));
    r.run("edit.undo", json!({}));
    r.sync();
    assert_eq!((r.categories("Two"), r.there("INBOX", 2)), (vec!["Sale".to_string()], String::new()));
}

#[test]
fn an_answer_that_could_not_be_checked_holds_back_that_category_alone() {
    let mut r = Rig::new(ANY);
    r.categorize("One", "Work", true);
    r.sync();
    // Home went up, and the server didn't say so.
    r.imap.world().no_flags = true;
    r.categorize("One", "Home", true);
    r.sync();
    r.imap.world().no_flags = false;
    // Another program takes Work off: that is no doubt about Home.
    r.set_there("INBOX", 1, "\\Seen home");
    let two = r.id("Two");
    r.run("mail.flag", json!({"id": two}));
    r.sync();
    r.sync();
    assert_eq!((r.categories("One"), r.there("INBOX", 1)), (vec!["Home".to_string()], "\\Seen home".to_string()));
}

/// Until the owner says yes, no category's name leaves this computer: not of those given before
/// there was a question, and not of those given since.
#[test]
fn no_category_goes_up_before_the_owner_says_yes() {
    let imap = Rig::server(Some(ANY));
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let account = Rig::unasked(&mut s, &imap, "ada@example.org");
    let mut r = Rig { imap, s, account, told: Vec::new() };
    r.sync();
    r.categorize("One", "Private", true);
    let one = r.id("One");
    r.s.mailbox.message_mut(one).unwrap().forwarded = true;
    r.sync();
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One")), ("\\Seen $forwarded".to_string(), vec!["Private".to_string()]));
    assert_eq!((r.sent("rivate"), unpushed(&r.s, r.account)), (0, 0));
    // One given there shows here, and taken off here stays there.
    r.set_there("INBOX", 2, "later");
    r.sync();
    assert_eq!(r.categories("Two"), ["Sale", "later"]);
    r.categorize("Two", "later", false);
    r.sync();
    assert_eq!((r.there("INBOX", 2), r.categories("Two")), ("later".to_string(), vec!["Sale".to_string()]));
    // Nor after a no, whenever it was given.
    answer_categories(&mut r.s, account, false).unwrap();
    r.categorize("Two", "Private", true);
    r.sync();
    assert_eq!((r.sent("rivate"), unpushed(&r.s, r.account)), (0, 0));
    // After a yes, all of it: those given before too.
    answer_categories(&mut r.s, account, true).unwrap();
    assert_eq!(unpushed(&r.s, r.account), 2);
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.there("INBOX", 2)), ("\\Seen $forwarded private".to_string(), "private".to_string()));
    // A no later sends no more, and takes nothing off there.
    answer_categories(&mut r.s, account, false).unwrap();
    r.categorize("One", "Private", false);
    r.sync();
    assert_eq!((r.there("INBOX", 1), r.categories("One").len()), ("\\Seen $forwarded private".to_string(), 0));
}

/// The answer is no change of the mailbox's: an undo (an agent's too) neither brings a yes back nor
/// takes a no away; and it is about the server and the name it was asked about.
#[test]
fn the_answer_outlives_an_undo_and_not_another_server() {
    let mut r = Rig::new(ANY);
    let answer = |r: &Rig| r.s.mailbox.account(r.account).unwrap().categories_on_server();
    r.categorize("One", "Work", true);
    r.run("account.edit", json!({"id": r.account, "displayName": "Ada"}));
    answer_categories(&mut r.s, r.account, false).unwrap();
    r.run("edit.undo", json!({}));
    assert_eq!(answer(&r), Some(false));
    r.run("edit.undo", json!({}));
    assert_eq!(answer(&r), Some(false));
    answer_categories(&mut r.s, r.account, true).unwrap();
    r.run("edit.redo", json!({}));
    assert_eq!(answer(&r), Some(true));
    // No command gives it: not a field of the account's, nor one of the window's here.
    answer_categories(&mut r.s, r.account, false).unwrap();
    r.run("account.edit", json!({"id": r.account, "categoriesOnServer": true, "keepCategories": {"keep": true}}));
    assert!(r.s.run("ui.categoriesOnServer", &json!({"account": r.account, "value": true})).is_err());
    assert_eq!(answer(&r), Some(false));
    answer_categories(&mut r.s, r.account, true).unwrap();
    r.run("account.edit", json!({"id": r.account, "username": "someone.else"}));
    assert_eq!(answer(&r), None);
}

/// A copy put on the server of an account that hasn't said yes names only what its sender wrote.
#[test]
fn a_message_moved_there_takes_no_category_of_the_owners_along_before_a_yes() {
    let mut r = Rig::new(ANY);
    let other = Rig::server(Some(ANY));
    other.world().mailbox("INBOX").messages.clear();
    let account = Rig::unasked(&mut r.s, &other, "ada@example.net");
    r.sync_of(account);
    r.categorize("One", "Private", true);
    r.categorize("Two", "Private", true);
    let to = r.s.mailbox.folders.iter().find(|f| f.account == account && f.remote == "Archive").unwrap().id;
    for subject in ["One", "Two"] {
        let id = r.id(subject);
        r.run("mail.move", json!({"id": id, "folder": to}));
    }
    for _ in 0..3 {
        r.sync_of(account);
    }
    let there: Vec<String> =
        other.world().mailbox("Archive").messages.iter().map(|m| format!("{} {}", m.flags, String::from_utf8_lossy(&m.body))).collect();
    assert_eq!(there.len(), 2);
    assert!(there.iter().all(|m| !m.contains("rivate")) && there.iter().any(|m| m.contains("Keywords: Sale\r\n")), "{there:?}");
    assert!(["One", "Two"].iter().all(|s| r.categories(s).contains(&"Private".to_string())), "they stay here");
}

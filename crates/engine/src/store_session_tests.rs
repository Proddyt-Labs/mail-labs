// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Content kept on disk as a session uses it: what Undo holds through a sweep, a search and a
//! rule that read bodies, and what bringing content in counts as (review of #87).

use std::sync::Mutex;

use mailcraft_model::{Action, Condition, ContentRef, Rule};

use super::*;
use crate::{CmdError, CommandSpec, Registry};

/// The message of `mb` with a long text and a file of its own, both kept outside the mailbox file.
fn with_text_and_file(mb: &Mailbox) -> Id {
    first_with(mb, |m| m.body.text.len() > INLINE_MAX && m.attachments.iter().any(|a| a.data.len() > INLINE_MAX && a.name.starts_with("file-")))
}

/// The index of `m`'s own file.
fn file_index(m: &Message) -> usize {
    m.attachments.iter().position(|a| a.name.starts_with("file-")).unwrap()
}

#[test]
fn undo_after_a_sweep_brings_back_the_files_of_a_message_read_before_it_was_deleted() {
    let tmp = Temp::new("undo-viewed");
    let path = tmp.file();
    let mb = mailbox(24);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let victim = with_text_and_file(&mb);
    let i = file_index(mb.message(victim).unwrap());
    // Read in the reading pane: its text comes in; its file stays on disk.
    s.sel.messages = vec![victim];
    assert_eq!(s.load_for_display(victim), Ok(true));
    assert!(!s.mailbox.message(victim).unwrap().attachments[i].is_loaded());
    // Shift+Delete, the autosave, the first sweep, then Ctrl+Z.
    s.run("mail.deletePermanently", &json!({"ids": [victim]})).unwrap();
    // The message Shift+Delete went to is read in the reading pane (#2004), which Undo leaves.
    let mut after = mb.clone();
    if let Some(next) = s.sel.focus() {
        after.message_mut(next).unwrap().read = true;
    }
    save(&path, &s.mailbox).unwrap();
    sweep(&path, Duration::ZERO).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    clear_cache();
    let was = mb.message(victim).unwrap();
    assert_eq!(s.content(victim, crate::Part::Attachment(i)).unwrap().as_slice(), was.attachments[i].data.as_slice());
    save(&path, &s.mailbox).unwrap();
    assert!(whole(&path) == after);
}

#[test]
fn undo_after_a_sweep_brings_back_a_body_that_was_let_go_of_before_the_delete() {
    let tmp = Temp::new("undo-evicted");
    let path = tmp.file();
    let mb = mailbox(24);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let kept: Vec<Id> = newest_first(&mb).into_iter().filter(|id| s.mailbox.message(*id).unwrap().body_is_kept()).collect();
    let largest = kept.iter().map(|id| body_outside(mb.message(*id).unwrap())).max().unwrap();
    s.loaded_budget = largest;
    // The first is read, then the others, until it is let go of again.
    let victim = kept[0];
    assert_eq!(s.load_for_display(victim), Ok(true));
    for id in &kept[1..] {
        s.load_for_display(*id).unwrap();
    }
    assert!(s.mailbox.message(victim).unwrap().body_is_kept(), "its body went back to disk");
    s.run("mail.deletePermanently", &json!({"ids": [victim]})).unwrap();
    save(&path, &s.mailbox).unwrap();
    sweep(&path, Duration::ZERO).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    clear_cache();
    let was = mb.message(victim).unwrap();
    assert_eq!(s.content(victim, crate::Part::Text).unwrap().as_slice(), was.body.text.as_bytes());
    save(&path, &s.mailbox).unwrap();
    assert!(whole(&path) == mb);
}

#[test]
fn a_search_under_a_small_budget_finds_every_match_and_stays_within_it() {
    let tmp = Temp::new("search-budget");
    let path = tmp.file();
    let mut mb = mailbox(24);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    let mut with_word = 0;
    for id in ids {
        let m = mb.message_mut(id).unwrap();
        if m.body.text.len() > INLINE_MAX {
            m.body.text.push_str("A word: zymurgy.\n");
            // (Its HTML, when it has some, is what is shown and searched.)
            m.body.html = m.body.html.take().map(|h| h.replace("</body>", "<p>A word: zymurgy.</p></body>"));
            with_word += 1;
        }
    }
    assert_eq!(with_word, 16);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let largest = mb.messages.values().map(|m| body_outside(m)).max().unwrap();
    // Room for about one body: every one brought in pushes an earlier one out.
    s.loaded_budget = largest;
    s.view.search = "zymurgy".into();
    let rows = s.rows();
    assert_eq!((rows.len(), s.unsearched), (16, 0));
    assert!(s.resident_bytes() <= largest * 2, "{} bytes kept", s.resident_bytes());
    assert!(s.mailbox.messages.values().filter(|m| m.body_is_kept()).count() > 8, "most went back to disk");
    // Searched again with them on disk, it finds them again; a word nobody wrote, nothing.
    s.view.search = "zymurgy ".into();
    assert_eq!(s.rows().len(), 16);
    s.view.search = "xylophone".into();
    assert_eq!((s.rows().len(), s.unsearched), (0, 0));
    // However long it is given (past what the clock can say), it never panics.
    s.search_time = Duration::MAX;
    s.view.search = "zymurgy  ".into();
    assert_eq!(s.rows().len(), 16);
}

/// Bodies kept on disk that a search had no time to bring in are counted as not searched, once
/// each, never taken for no match (eighth review); one matched as it is let go of again is worked
/// out within the search's budget, and with none left is counted too.
#[test]
fn a_search_counts_the_bodies_on_disk_it_didnt_read_once_each() {
    use mailcraft_model::shown::remembered;
    let tmp = Temp::new("search-unread");
    let path = tmp.file();
    let mut mb = mailbox(24);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for id in ids {
        let m = mb.message_mut(id).unwrap();
        if m.body.text.len() > INLINE_MAX {
            m.body.text.push_str("A word: zymurgy.\n");
            m.body.html = m.body.html.take().map(|h| h.replace("</body>", "<p>A word: zymurgy.</p></body>"));
        }
    }
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let largest = mb.messages.values().map(|m| body_outside(m)).max().unwrap();
    s.loaded_budget = largest;
    let on_disk = |s: &Session| {
        let in_view = crate::list::in_view(s);
        s.mailbox.messages.values().filter(|m| in_view(m) && m.body_is_kept()).count()
    };
    let kept = on_disk(&s);
    assert!(kept >= 16, "{kept}");
    // No time to bring any in: each is counted, once.
    s.search_time = Duration::ZERO;
    s.view.search = "zymurgy".into();
    assert_eq!((s.rows().len(), s.unsearched), (0, kept));
    // Time, but no work: brought in and let go of again, each with HTML is left unread.
    s.search_time = Duration::from_secs(3600);
    s.search_work = 0;
    s.view.search = "zymurgy ".into();
    let before = remembered::worked();
    let found = s.rows().len();
    assert_eq!(remembered::worked(), before, "no body worked out");
    let with_html = mb.messages.values().filter(|m| m.body.text.contains("zymurgy") && m.body.html.is_some()).count();
    // (Those another test read already are remembered, and found for nothing.)
    assert!(found >= 16 - with_html, "{found} found");
    // A list built without bringing anything in (a question put to the owner) has what this search
    // found of the bodies it let go of again.
    assert_eq!(crate::list::rows(&s).len(), found);
    // Of another search (or the mailbox changed: `list_state`), it has none of them.
    s.view.search = "xylophone".into();
    assert_eq!(crate::list::rows(&s).len(), 0);
    let in_view = {
        let in_view = crate::list::in_view(&s);
        s.mailbox.messages.values().filter(|m| in_view(m)).count()
    };
    assert!(found + s.unsearched >= 16 && found + s.unsearched <= in_view, "{found} found, {} left of {in_view}", s.unsearched);
}

/// A mailbox at `path` with two letters from Zoe that say "quixotic": rule "Keep" files those
/// that say it, rule "Bin" deletes the rest of Zoe's. With no time to read, the second one's rules
/// wait; saved and opened again (as after a restart, or after a crash, from the last save) with
/// its body on disk (bodies of their own, `tag`: what was read is remembered across the
/// program). Returns the session, its account, Archive and the one that waits.
fn rules_waiting_reopened(path: &Path, tag: &str) -> (Session, Id, Id, Id) {
    use mailcraft_model::sync::{FolderDelta, SyncResult};
    use mailcraft_model::{Address, Body, FolderKind};
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let first = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 1, complete: true, ..Default::default() };
    crate::cmd::account::apply_sync(&mut s, SyncResult { account: a, folders: vec![first], ..Default::default() }).unwrap();
    let archive = s.mailbox.folder_of_kind(a, FolderKind::Archive).unwrap();
    let keep = json!({"name": "Keep", "conditions": [{"type": "bodyContains", "value": "quixotic"}], "actions": [{"type": "moveTo", "value": archive}], "stop": true});
    s.run("rules.add", &keep).unwrap();
    let bin = json!({"name": "Bin", "conditions": [{"type": "fromContains", "value": "zoe"}], "exceptions": [{"type": "bodyContains", "value": "quixotic"}], "actions": [{"type": "delete"}]});
    s.run("rules.add", &bin).unwrap();
    (s.rule_work, s.rule_period) = (1, Duration::ZERO);
    let new = (2..=3)
        .map(|uid| Message {
            uid,
            from: Address::new("Zoe Park", "zoe@example.org"),
            subject: format!("Letter {uid}"),
            message_id: format!("{tag}-{uid}@example.org"),
            body: Body { text: String::new(), html: Some(format!("<p>A quixotic plan {tag} {uid}.</p>{}", "<p>Synthetic words.</p>".repeat(200))) },
            ..Default::default()
        })
        .collect();
    let delta = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 3, new, ..Default::default() };
    crate::cmd::account::apply_sync(&mut s, SyncResult { account: a, folders: vec![delta], ..Default::default() }).unwrap();
    let waiting: Vec<Id> = s.mailbox.messages.values().filter(|m| m.rules_waiting.is_some()).map(|m| m.id).collect();
    let [id] = waiting[..] else { panic!("one waits: {waiting:?}") };
    save(path, &s.mailbox).unwrap();
    clear_cache();
    let mut s = session_without_bodies(path);
    (s.rule_work, s.rule_period) = (1, Duration::ZERO);
    assert!(s.mailbox.message(id).unwrap().body_is_kept(), "its body is on disk");
    (s, a, archive, id)
}

/// Mail whose rules waited for its body to be read, opened again with the body on disk: it is
/// brought in for the rules, which read its words, never nothing in their place. A rule that
/// deletes mail unless its text says something doesn't delete it for want of reading it.
#[test]
fn rules_that_wait_read_the_body_kept_on_disk_when_the_mailbox_is_opened_again() {
    let tmp = Temp::new("rules-wait-reopen");
    let (mut s, a, archive, id) = rules_waiting_reopened(&tmp.file(), "reopen-read");
    crate::cmd::account::apply_sync(&mut s, mailcraft_model::sync::SyncResult { account: a, ..Default::default() }).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.folder, m.rules_waiting.is_some()), (archive, false));
    assert_eq!(s.mailbox.messages.values().filter(|m| m.folder == archive).count(), 2);
}

#[test]
fn waiting_rules_count_saved_body_loads_against_the_period_budget() {
    use mailcraft_model::{Body, FlagStatus, FolderKind, RulesWaiting};

    let tmp = Temp::new("waiting-rules-load-budget");
    let path = tmp.file();
    let mut session = Session::empty();
    let added = session.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    let inbox = session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    // A rule that used to need the body was removed while these messages waited.
    session
        .run(
            "rules.add",
            &json!({"name": "Flag reports", "conditions": [{"type": "subjectContains", "value": "Report"}], "actions": [{"type": "flag"}]}),
        )
        .unwrap();
    let line = "Routine status update.\n";
    let body = Body { text: line.repeat(INLINE_MAX / line.len() + 1), html: None };
    let [first, second] = ["Report one", "Report two"].map(|subject| {
        let waiting = RulesWaiting { folder: inbox, deferred: true, ..Default::default() };
        session
            .mailbox
            .add_message(Message {
                folder: inbox,
                account,
                subject: subject.into(),
                body: body.clone(),
                rules_waiting: Some(Box::new(waiting)),
                ..Default::default()
            })
            .unwrap()
    });
    save(&path, &session.mailbox).unwrap();
    clear_cache();
    let mut session = session_without_bodies(&path);
    let bytes = body.text.len() as u64;
    assert_eq!(session.mailbox.message(first).unwrap().kept_body_bytes(), Some(bytes));
    assert_eq!(session.mailbox.message(second).unwrap().kept_body_bytes(), Some(bytes));
    (session.rule_work, session.rule_period) = (bytes + bytes / 2, Duration::ZERO);

    session.rules_tick();
    let done = session.mailbox.message(first).unwrap();
    assert_eq!(done.flag, FlagStatus::Flagged);
    assert!(done.rules_waiting.is_none());
    let still_waiting = session.mailbox.message(second).unwrap();
    assert!(still_waiting.body_is_kept() && still_waiting.rules_waiting.is_some());

    // A fresh period always lets the first body through, even when it exceeds the budget.
    session.rule_work = 1;
    session.rules_tick();
    let done = session.mailbox.message(second).unwrap();
    assert_eq!(done.flag, FlagStatus::Flagged);
    assert!(done.rules_waiting.is_none());
}

/// One whose body on disk can't be read: its rules wait on, at every turn, and never read the
/// notice put in the body's place (which doesn't say "quixotic": "Bin" would delete it). It is
/// not here whole (`Message::partly_here`) until a read succeeds.
#[test]
fn rules_that_wait_never_read_a_body_that_couldnt_be_read() {
    let tmp = Temp::new("rules-wait-unread");
    let path = tmp.file();
    let (mut s, a, _, id) = rules_waiting_reopened(&path, "reopen-unread");
    let inbox = s.mailbox.message(id).unwrap().folder;
    fs::remove_dir_all(blob_dir(&path)).unwrap();
    clear_cache();
    for _ in 0..3 {
        crate::cmd::account::apply_sync(&mut s, mailcraft_model::sync::SyncResult { account: a, ..Default::default() }).unwrap();
    }
    let m = s.mailbox.message(id).unwrap();
    assert!(m.kept.as_deref().is_some_and(|k| k.failed), "its read failed");
    assert_eq!((m.folder, m.rules_waiting.is_some()), (inbox, true));
    // Nor once the notice is all its body is, with nothing left on disk to bring in.
    let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap());
    m.body = mailcraft_model::Body { text: crate::store_placeholder().to_string(), html: None };
    m.kept = Some(Box::new(mailcraft_model::KeptBody { failed: true, ..Default::default() }));
    assert!(!m.body_is_kept());
    crate::cmd::account::apply_sync(&mut s, mailcraft_model::sync::SyncResult { account: a, ..Default::default() }).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.folder, m.rules_waiting.is_some()), (inbox, true));
}

#[test]
fn a_rule_that_reads_the_body_reads_one_kept_on_disk() {
    let tmp = Temp::new("rule-body");
    let path = tmp.file();
    let mut mb = mailbox(24);
    let old = *newest_first(&mb).iter().rev().find(|id| mb.message(**id).unwrap().body.text.len() > INLINE_MAX).unwrap();
    mb.message_mut(old).unwrap().body.text.push_str("Only here: quixotic.\n");
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    assert!(s.mailbox.message(old).unwrap().body_is_kept());
    let inbox = s.mailbox.inbox().unwrap();
    let target = s.mailbox.folders.iter().find(|f| f.id != inbox).unwrap().id;
    let id = s.mailbox.alloc_id();
    s.mailbox.rules.push(Rule {
        id,
        name: "Quixotic".into(),
        enabled: true,
        conditions: vec![Condition::BodyContains(vec!["quixotic".into()])],
        actions: vec![Action::MoveTo(target)],
        stop: false,
        ..Default::default()
    });
    let said = s.run("rules.run", &json!({"folder": inbox})).unwrap();
    assert_eq!(said["matched"].as_u64(), Some(1));
    assert_eq!(s.mailbox.message(old).unwrap().folder, target);
}

/// A command that brings a whole message in, changes it, and fails.
fn load_then_fail(s: &mut Session, v: &Value) -> crate::CmdResult {
    let id = v["id"].as_u64().unwrap_or(0);
    s.load_where(id, |_| true)?;
    if let Ok(m) = s.mailbox.message_mut(id) {
        m.read = true;
    }
    Err(CmdError::Failed("it fails".into()))
}

/// The bytes of `m`'s body and files in memory.
fn held(m: &Message) -> u64 {
    (m.body.text.len() + m.body.html.as_ref().map_or(0, String::len) + m.attachments.iter().map(|a| a.data.len()).sum::<usize>()) as u64
}

#[test]
fn bringing_content_in_is_no_change_and_a_failed_command_keeps_what_it_brought_counted() {
    let tmp = Temp::new("load-no-change");
    let path = tmp.file();
    let mb = mailbox(24);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let kept: Vec<Id> = newest_first(&mb).into_iter().filter(|id| s.mailbox.message(*id).unwrap().body_is_kept()).collect();
    // A command that reads a message brings its text in: nothing to undo, save or redraw.
    let (rev, first) = (s.rev(), kept[0]);
    let before = held(s.mailbox.message(first).unwrap());
    s.run("mail.get", &json!({"id": first})).unwrap();
    assert!(!s.mailbox.message(first).unwrap().body_is_kept());
    assert!(s.rev() == rev && !s.dirty && !s.can_undo());
    assert_eq!(s.resident_bytes(), held(s.mailbox.message(first).unwrap()) - before);

    // A command that fails after bringing content in leaves the mailbox as it was, but for that
    // content, which stays, counted.
    let mut specs = crate::cmd::registry().all().to_vec();
    specs.push(CommandSpec::new("test.loadThenFail", "Load Then Fail", "Test", load_then_fail));
    s.registry = Arc::new(Registry::new(specs));
    let other = with_text_and_file(&mb);
    let (counted, before) = (s.resident_bytes(), held(s.mailbox.message(other).unwrap()));
    assert!(s.run("test.loadThenFail", &json!({"id": other})).is_err());
    let m = s.mailbox.message(other).unwrap();
    assert!(!m.read && m.is_loaded());
    assert_eq!(s.resident_bytes(), counted + held(m) - before);
    assert!(!s.dirty && !s.can_undo());
}

#[test]
fn a_body_brought_in_before_a_file_that_fails_is_counted() {
    let tmp = Temp::new("load-partial");
    let path = tmp.file();
    let mb = mailbox(24);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let id = with_text_and_file(&mb);
    let was = mb.message(id).unwrap();
    fs::remove_file(blob_file(&path, &was.attachments[file_index(was)].data)).unwrap();
    let before = held(s.mailbox.message(id).unwrap());
    assert!(s.load_where(id, |_| true).is_err());
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.body_is_kept() && m.body.text == was.body.text);
    assert_eq!(s.resident_bytes(), held(m) - before);
    assert!(s.resident_bytes() > 0);
}

/// A source of content that notes the length of everything asked of it.
struct Noting {
    asked: Mutex<Vec<u64>>,
}

impl crate::io::ContentSource for Noting {
    fn fetch(&self, mailbox: &Path, r: &ContentRef) -> Result<Arc<Vec<u8>>, String> {
        self.asked.lock().unwrap().push(r.len);
        Content.fetch(mailbox, r)
    }
}

#[test]
fn a_reply_reads_the_text_and_its_pictures_and_a_calendar_part_too_large_is_not_read() {
    let tmp = Temp::new("reply-parts");
    let path = tmp.file();
    let mut mb = mailbox(4);
    let inbox = mb.inbox().unwrap();
    let mut m = Message { folder: inbox, subject: "With a picture".into(), from: Address::new("Ada", "ada@example.org"), ..Default::default() };
    m.body.text = long_text(3);
    m.body.html = Some(format!("<html><body><p>{}</p><img src=\"cid:logo@pic.example\"></body></html>", long_text(4)));
    let logo = Attachment {
        content_id: "logo@pic.example".into(),
        ..Attachment::new("logo.png", "image/png", [b"\x89PNG\r\n\x1a\n".to_vec(), noise(31, 2_993)].concat())
    };
    m.attachments.push(logo);
    m.attachments.push(Attachment::new("report.bin", "application/octet-stream", noise(32, 9_003)));
    // An invitation too large to be read, and one that is not.
    m.attachments.push(Attachment::new("huge.ics", "text/calendar", noise(33, crate::session::MAX_CALENDAR_PART + 1)));
    m.attachments.push(Attachment::new("invite.ics", "text/calendar", b"BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".repeat(40)));
    let id = mb.add_message(m).unwrap();
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let noting = Arc::new(Noting { asked: Mutex::new(Vec::new()) });
    s.content_source = Some(noting.clone());

    s.run("mail.reply", &json!({"id": id})).unwrap();
    let asked = std::mem::take(&mut *noting.asked.lock().unwrap());
    assert!(asked.contains(&3_001), "the picture is read: {asked:?}");
    assert!(!asked.contains(&9_003), "the file isn't: {asked:?}");
    let quote = s.compose.as_ref().unwrap().quote.as_ref().unwrap();
    assert_eq!(quote.pictures.len(), 1);
    assert_eq!(quote.pictures[0].data.len(), 3_001);
    s.compose = None;

    // Shown, the small invitation comes in; the large one stays where it is, and is not wanted.
    s.sel.messages = vec![id];
    s.load_for_display(id).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.attachments[3].is_loaded() && !m.attachments[2].is_loaded() && !m.attachments[1].is_loaded());
    assert!(!s.needs_load_for_display(id));
    noting.asked.lock().unwrap().clear();
    let _ = s.run("calendar.invitation", &json!({"message": id}));
    let large = (crate::session::MAX_CALENDAR_PART + 1) as u64;
    assert!(!noting.asked.lock().unwrap().contains(&large));
}

/// A picture kept on disk that only a narrow pane shows is read for a reply asked for where the
/// message was read narrow, and carried with it; asked for where it was read wide, it is neither.
#[test]
fn a_reply_carries_a_picture_only_the_pane_it_was_read_in_shows() {
    for (width, carried) in [(800.0, true), (1600.0, false)] {
        let tmp = Temp::new("reply-narrow-picture");
        let path = tmp.file();
        let mut mb = mailbox(4);
        let inbox = mb.inbox().unwrap();
        let mut m = Message { folder: inbox, subject: "Narrow".into(), from: Address::new("Ada", "ada@example.org"), ..Default::default() };
        m.body.html = Some(format!(
            "<html><head><style>@media (min-width:900px){{.n{{display:none}}}}</style></head><body><p>{}</p><div class=n><img src=\"cid:logo@pic.example\"></div></body></html>",
            long_text(4)
        ));
        m.attachments.push(Attachment {
            content_id: "logo@pic.example".into(),
            ..Attachment::new("logo.png", "image/png", [b"\x89PNG\r\n\x1a\n".to_vec(), noise(31, 2_993)].concat())
        });
        let id = mb.add_message(m).unwrap();
        save(&path, &mb).unwrap();
        clear_cache();
        let mut s = session_without_bodies(&path);
        assert!(!s.mailbox.message(id).unwrap().attachments[0].is_loaded());
        s.read_at(id, crate::ReadIn::Pane, mailcraft_html::Env::for_pane(width, false), false);
        s.run("mail.reply", &json!({"id": id})).unwrap();
        let quote = s.compose.as_ref().unwrap().quote.as_ref().unwrap();
        assert_eq!(quote.html.contains("cid:logo@pic.example"), carried, "{width}");
        assert_eq!(quote.pictures.len(), usize::from(carried), "{width}");
        assert!(quote.pictures.iter().all(|p| p.data.len() == 3_001), "{width}");
    }
}

/// With more looks than are read, only the parts an `<img>` asks for are brought in: a file no
/// `<img>` names, gone from the disk, keeps neither a reply nor the pane from the message.
#[test]
fn past_the_most_looks_a_file_no_img_asks_for_is_not_read() {
    let tmp = Temp::new("reply-many-looks");
    let path = tmp.file();
    let mut mb = mailbox(4);
    let inbox = mb.inbox().unwrap();
    let mut m = Message { folder: inbox, subject: "Many looks".into(), from: Address::new("Ada", "ada@example.org"), ..Default::default() };
    let looks: String = (0..40).map(|i| format!("@media (max-width:{}px){{.x{i}{{color:red}}}}", 300 + i * 10)).collect();
    m.body.html = Some(format!(
        "<html><head><style>.h{{display:none}}{looks}</style></head><body><p>{}</p><p class=h><img src=\"cid:logo@pic.example\"></p></body></html>",
        long_text(4)
    ));
    m.attachments.push(Attachment {
        content_id: "logo@pic.example".into(),
        ..Attachment::new("logo.png", "image/png", [b"\x89PNG\r\n\x1a\n".to_vec(), noise(31, 2_993)].concat())
    });
    let report = noise(32, 9_003);
    m.attachments.push(Attachment { content_id: "report@pic.example".into(), ..Attachment::new("report.pdf", "application/pdf", report.clone()) });
    let id = mb.add_message(m).unwrap();
    save(&path, &mb).unwrap();
    clear_cache();
    fs::remove_file(blob_file(&path, &report)).unwrap();
    let mut s = session_without_bodies(&path);
    s.run("mail.reply", &json!({"id": id})).unwrap();
    s.compose = None;
    s.load_for_display(id).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.attachments[0].is_loaded(), "a look not read may draw it");
    assert!(!m.attachments[1].is_loaded() && !s.needs_load_for_display(id));
}

#[test]
fn run_rules_now_reads_an_invitation_but_not_a_calendar_part_too_large_to_be_shown() {
    let tmp = Temp::new("rules-calendar");
    let path = tmp.file();
    let mut mb = mailbox(4);
    let inbox = mb.inbox().unwrap();
    let invite = b"BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n".iter().chain(&b"BEGIN:VEVENT\r\nEND:VEVENT\r\n".repeat(60)).copied().collect::<Vec<u8>>();
    let mut asks = Message { folder: inbox, subject: "Planning".into(), from: Address::new("Ada", "ada@example.org"), ..Default::default() };
    asks.attachments.push(Attachment::new("invite.ics", "text/calendar", invite));
    let mut huge = Message { folder: inbox, subject: "Huge".into(), from: Address::new("Ada", "ada@example.org"), ..Default::default() };
    huge.attachments.push(Attachment::new("huge.ics", "text/calendar", noise(34, crate::session::MAX_CALENDAR_PART + 1)));
    let plain = Message { folder: inbox, subject: "Lunch".into(), from: Address::new("Ada", "ada@example.org"), ..Default::default() };
    let (asks, huge, plain) = (mb.add_message(asks).unwrap(), mb.add_message(huge).unwrap(), mb.add_message(plain).unwrap());
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let noting = Arc::new(Noting { asked: Mutex::new(Vec::new()) });
    s.content_source = Some(noting.clone());
    let id = s.mailbox.alloc_id();
    s.mailbox.rules.push(Rule {
        id,
        name: "Meetings".into(),
        enabled: true,
        conditions: vec![Condition::MeetingRequest],
        actions: vec![Action::Flag],
        stop: false,
        ..Default::default()
    });
    let id = s.mailbox.alloc_id();
    s.mailbox.rules.push(Rule {
        id,
        name: "Not meetings".into(),
        enabled: true,
        conditions: vec![Condition::FromContains(vec!["ada".into()])],
        exceptions: vec![Condition::MeetingRequest],
        actions: vec![Action::Delete],
        stop: false,
        ..Default::default()
    });
    s.run("rules.run", &json!({"folder": inbox})).unwrap();
    // The invitation is read, flagged and kept; mail that isn't one is deleted.
    assert_eq!(s.mailbox.message(asks).map(|m| (m.flag, m.folder)), Some((mailcraft_model::FlagStatus::Flagged, inbox)));
    let deleted = s.mailbox.folder_of_kind(s.mailbox.message(plain).unwrap().account, mailcraft_model::FolderKind::Deleted);
    assert_eq!(s.mailbox.message(plain).map(|m| m.folder), deleted);
    // The part too large to be shown isn't asked for, and what it is can't be told: neither rule
    // acts on it, and it isn't deleted for not being an invitation.
    let large = (crate::session::MAX_CALENDAR_PART + 1) as u64;
    assert!(!noting.asked.lock().unwrap().contains(&large));
    let huge = s.mailbox.message(huge).unwrap();
    assert!(!huge.attachments[0].is_loaded());
    assert_eq!((huge.flag, huge.folder), (mailcraft_model::FlagStatus::None, inbox));
}

#[test]
fn a_result_opened_during_a_search_that_reads_bodies_does_not_search_again() {
    let tmp = Temp::new("search-open");
    let path = tmp.file();
    let mut mb = mailbox(24);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for id in ids {
        let m = mb.message_mut(id).unwrap();
        if m.body.text.len() > INLINE_MAX {
            m.body.text.push_str("A word: zymurgy.\n");
            // (Its HTML, when it has some, is what is shown and searched.)
            m.body.html = m.body.html.take().map(|h| h.replace("</body>", "<p>A word: zymurgy.</p></body>"));
        }
    }
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let noting = Arc::new(Noting { asked: Mutex::new(Vec::new()) });
    s.content_source = Some(noting.clone());
    s.loaded_budget = mb.messages.values().map(|m| body_outside(m)).max().unwrap();
    s.view.search = "zymurgy".into();
    let rows = s.rows();
    assert_eq!((rows.len(), s.unsearched), (16, 0));
    // A result whose body went back to disk is opened: its body comes in, and only it.
    let opened = rows.iter().map(|r| r.id).find(|id| s.mailbox.message(*id).unwrap().body_is_kept()).unwrap();
    s.sel.messages = vec![opened];
    noting.asked.lock().unwrap().clear();
    assert_eq!(s.load_for_display(opened), Ok(true));
    assert!(!noting.asked.lock().unwrap().is_empty());
    noting.asked.lock().unwrap().clear();
    // The list is built again (the load is seen) without bringing anything in, and still finds all.
    let again = s.rows();
    assert!(noting.asked.lock().unwrap().is_empty(), "searched again: {:?}", noting.asked.lock().unwrap());
    assert_eq!((again.len(), s.unsearched), (16, 0));
    // A different search does read again.
    s.view.search = "zymurgy ".into();
    assert_eq!(s.rows().len(), 16);
    assert!(!noting.asked.lock().unwrap().is_empty());
}

#[test]
fn a_pending_draft_and_an_outbox_message_reopened_from_disk_go_up_with_their_real_content() {
    use mailcraft_model::FolderKind;
    use mailcraft_model::sync::{DraftState, ServerDraft};
    let tmp = Temp::new("graph-up-whole");
    let path = tmp.file();
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let account = s.run("account.add", &json!({"email": "avery@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let file = noise(41, 9_001);
    let text = long_text(5);
    let message = |folder: Id, subject: &str| {
        let mut m =
            Message { account, folder, draft: true, subject: subject.into(), to: vec![Address::new("Kit", "kit@example.org")], ..Default::default() };
        m.body.text = text.clone();
        m.attachments.push(Attachment::new("plan.bin", "application/octet-stream", file.clone()));
        m
    };
    // Never up yet: everything goes. Up before, then retitled: only the subject goes.
    let mut fresh = message(drafts, "Fresh");
    fresh.server_draft = Some(ServerDraft { marker: "mailcraft-draft-a".into(), pending: true, saves: 1, ..Default::default() });
    let mut retitled = message(drafts, "Before");
    retitled.server = Some(mailcraft_model::sync::ServerMessage { id: "AAkA-retitled".into(), ..Default::default() });
    retitled.server_draft = Some(ServerDraft {
        marker: "mailcraft-draft-b".into(),
        synced: Some(DraftState::of(&retitled)),
        pending: true,
        saves: 2,
        ..Default::default()
    });
    retitled.subject = "After".into();
    let mut sending = message(outbox, "Going");
    sending.draft = false;
    let fresh = s.mailbox.add_message(fresh).unwrap();
    let retitled = s.mailbox.add_message(retitled).unwrap();
    let sending = s.mailbox.add_message(sending).unwrap();
    save(&path, &s.mailbox).unwrap();
    clear_cache();
    // After a restart, their bodies and files are on disk.
    let s = session_without_bodies(&path);
    for id in [fresh, retitled, sending] {
        let m = s.mailbox.message(id).unwrap();
        assert!(m.attachments.iter().all(|a| !a.is_loaded()), "kept on disk");
    }
    let req = crate::cmd::graph_mail::graph_mail_request(&s, account).unwrap();
    let up = |id: Id| req.drafts.iter().find(|d| d.message == id).unwrap();
    let whole = up(fresh);
    assert!(whole.body.as_ref().unwrap().content.contains(text.lines().next().unwrap()));
    let here = &whole.attachments.as_ref().unwrap().here;
    assert_eq!((here.len(), here[0].data.as_slice(), here[0].size), (1, file.as_slice(), file.len() as u64));
    let changed = up(retitled);
    assert_eq!(changed.subject.as_deref(), Some("After"));
    assert!(changed.body.is_none() && changed.attachments.is_none(), "nothing else looks changed");
    let send = req.sends.iter().find(|u| u.message == sending).unwrap();
    let mime = send.mime.as_ref().unwrap();
    assert_eq!((mime.body.text.as_str(), mime.attachments[0].data.as_slice()), (text.as_str(), file.as_slice()));
    // Reading them changed nothing in the mailbox.
    assert!(!s.dirty);
    // A file gone from disk: that one isn't sent or sent up empty, it waits.
    fs::remove_file(blob_file(&path, &file)).unwrap();
    clear_cache();
    let req = crate::cmd::graph_mail::graph_mail_request(&s, account).unwrap();
    assert!(req.sends.is_empty() && req.drafts.is_empty(), "{:?} {:?}", req.sends.len(), req.drafts.len());
}

/// #575 review: arranged by attachments, an invitation whose calendar part waits on disk, and a
/// message whose HTML waits on disk with a picture it never shows, stay where they are when they
/// are opened and when they are let go of again. Only the picture's paperclip changes when
/// its HTML is read. The sort goes by the list of parts alone.
#[test]
fn arranged_by_attachments_opening_a_message_or_letting_it_go_never_moves_it() {
    let tmp = Temp::new("sort-files");
    let path = tmp.file();
    let mut mb = mailbox(12);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for &id in &ids {
        mb.message_mut(id).unwrap().attachments.clear();
    }
    let (invite, logo) = (ids[3], ids[8]);
    // As Exchange sends them: the calendar part is past `INLINE_MAX`.
    let mut ics = b"BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\n".to_vec();
    ics.extend("X-PAD:0123456789\r\n".repeat(200).bytes());
    ics.extend(b"END:VEVENT\r\nEND:VCALENDAR\r\n");
    mb.message_mut(invite).unwrap().attachments.push(Attachment::new("invite.ics", "text/calendar", ics));
    // A signature logo with a Content-ID that no `cid:` in the HTML names.
    let m = mb.message_mut(logo).unwrap();
    m.body.html = Some(format!("<p>{}</p>", "Regards. ".repeat(300)));
    m.attachments.push(Attachment {
        content_id: "logo@x.example".into(),
        inline: true,
        ..Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec())
    });
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    assert!(!s.mailbox.message(invite).unwrap().attachments[0].is_loaded());
    assert!(s.mailbox.message(logo).unwrap().body_is_kept());
    s.run("view.sort", &json!({"by": "attachments"})).unwrap();
    let order = |s: &mut Session| s.rows().iter().map(|r| r.id).collect::<Vec<_>>();
    let clips = |s: &Session| [invite, logo].map(|id| crate::columns::has_files(s.mailbox.message(id).unwrap()));
    let (before, clipped) = (order(&mut s), clips(&s));
    assert_eq!(clipped, [false, false]);
    let at = before.iter().position(|&id| id == invite);
    s.run("mail.select", &json!({"id": invite})).unwrap();

    // Both are read whole. The picture gets a paperclip.
    for id in [invite, logo] {
        assert!(s.load_where(id, |_| true).unwrap());
    }
    assert_eq!(clips(&s), [false, true]);
    let opened = order(&mut s);
    assert_eq!(opened, before);
    assert_eq!(opened.iter().position(|&id| id == invite), at);

    // Let go of again: nothing selected, and room for next to nothing.
    s.run("mail.select", &json!({"ids": []})).unwrap();
    s.loaded_budget = 1;
    let other = *ids.iter().find(|id| ![invite, logo].contains(id)).unwrap();
    s.load_where(other, |_| true).unwrap();
    assert!(!s.mailbox.message(invite).unwrap().attachments[0].is_loaded());
    assert!(s.mailbox.message(logo).unwrap().body_is_kept());
    assert_eq!(clips(&s), clipped);
    assert_eq!(order(&mut s), before);
}

/// #575 review: a PDF in place (Apple Mail sends one with a `Content-ID` the HTML names) is a file:
/// a message of no server's with one sorts with files, as its row wears the paperclip; a picture
/// in place doesn't, and a part said to be of another type counts as a file whatever its bytes.
/// None of it moves as the message is opened and let go of again.
#[test]
fn arranged_by_attachments_a_pdf_in_place_sorts_with_files() {
    let tmp = Temp::new("sort-inline-pdf");
    let path = tmp.file();
    let mut mb = mailbox(12);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for &id in &ids {
        mb.message_mut(id).unwrap().attachments.clear();
    }
    let (pdf, picture, octets) = (ids[2], ids[5], ids[7]);
    let png = |len: usize| {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(len, 0);
        bytes
    };
    for (id, cid, part) in [
        (pdf, "doc1", Attachment::new("figures.pdf", "application/pdf", noise(11, 4_000))),
        (picture, "pic1", Attachment::new("chart.png", "image/png", png(4_000))),
        (octets, "pic2", Attachment::new("chart.png", "application/octet-stream", png(4_000))),
    ] {
        let m = mb.message_mut(id).unwrap();
        m.body.html = Some(format!("<p>{}</p><img src=\"cid:{cid}\">", "The figures. ".repeat(200)));
        m.attachments.push(Attachment { content_id: cid.into(), inline: true, ..part });
        assert_eq!((m.server_attachments, m.attachments_changed_here), (None, None));
    }
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    for id in [pdf, picture, octets] {
        let m = s.mailbox.message(id).unwrap();
        assert!(m.body_is_kept() && !m.attachments[0].is_loaded(), "{id} kept on disk");
    }
    s.run("view.sort", &json!({"by": "attachments"})).unwrap();
    let order = |s: &mut Session| s.rows().iter().map(|r| r.id).collect::<Vec<_>>();
    let sorted = |s: &Session| [pdf, picture, octets].map(|id| crate::columns::sorts_with_files(s.mailbox.message(id).unwrap()));
    let pdf_clip = |s: &Session| crate::columns::has_files(s.mailbox.message(pdf).unwrap());
    let before = order(&mut s);
    assert_eq!(sorted(&s), [true, false, true]);
    assert!(pdf_clip(&s), "the PDF wears the paperclip");
    // The only two with files make one end of the list, and the picture isn't among them.
    let ends = [&before[..2], &before[before.len() - 2..]];
    assert!(ends.iter().any(|end| end.contains(&pdf) && end.contains(&octets)), "{before:?}");

    // Opened: read whole, nothing moves.
    for id in [pdf, picture, octets] {
        assert!(s.load_where(id, |_| true).unwrap());
        assert!(s.mailbox.message(id).unwrap().attachments[0].is_loaded());
    }
    assert_eq!((order(&mut s), sorted(&s), pdf_clip(&s)), (before.clone(), [true, false, true], true));

    // Let go of again.
    s.loaded_budget = 1;
    let other = *ids.iter().find(|id| ![pdf, picture, octets].contains(id)).unwrap();
    s.load_where(other, |_| true).unwrap();
    for id in [pdf, picture, octets] {
        assert!(!s.mailbox.message(id).unwrap().attachments[0].is_loaded(), "{id} let go of");
    }
    assert_eq!((order(&mut s), sorted(&s), pdf_clip(&s)), (before, [true, false, true], true));
}

/// #575 review: a server's messages, arranged by attachments, go by what the server said of their
/// files: a calendar file attached, which reads as an invitation, sorts with files and wears the
/// paperclip, and neither changes as its bytes are read from disk and let go of again.
#[test]
fn arranged_by_attachments_a_servers_message_goes_by_what_its_server_said() {
    let tmp = Temp::new("sort-server-files");
    let path = tmp.file();
    let mut mb = mailbox(12);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for &id in &ids {
        mb.message_mut(id).unwrap().attachments.clear();
    }
    let (attached, invite) = (ids[3], ids[8]);
    let mut ics = b"BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\n".to_vec();
    ics.extend("X-PAD:0123456789\r\n".repeat(200).bytes());
    ics.extend(b"END:VEVENT\r\nEND:VCALENDAR\r\n");
    for (id, has) in [(attached, true), (invite, false)] {
        let m = mb.message_mut(id).unwrap();
        m.attachments.push(Attachment::new("invite.ics", "text/calendar", ics.clone()));
        m.server_attachments = Some(has);
    }
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    s.run("view.sort", &json!({"by": "attachments"})).unwrap();
    let order = |s: &mut Session| s.rows().iter().map(|r| r.id).collect::<Vec<_>>();
    let clips = |s: &Session| [attached, invite].map(|id| crate::columns::has_files(s.mailbox.message(id).unwrap()));
    let before = order(&mut s);
    let sorted = |id| crate::columns::sorts_with_files(s.mailbox.message(id).unwrap());
    assert_eq!([sorted(attached), sorted(invite)], [true, false]);
    assert_eq!(clips(&s), [true, false]);
    for id in [attached, invite] {
        assert!(!s.mailbox.message(id).unwrap().attachments[0].is_loaded());
        assert!(s.load_where(id, |_| true).unwrap());
    }
    assert_eq!((order(&mut s), clips(&s)), (before.clone(), [true, false]));
    s.loaded_budget = 1;
    let other = *ids.iter().find(|id| ![attached, invite].contains(id)).unwrap();
    s.load_where(other, |_| true).unwrap();
    assert!(!s.mailbox.message(attached).unwrap().attachments[0].is_loaded());
    assert_eq!((order(&mut s), clips(&s)), (before, [true, false]));
}

#[test]
fn a_file_mailbox_keeps_its_calendar_paperclips_when_attachment_bytes_are_released() {
    let tmp = Temp::new("calendar-paperclips");
    let path = tmp.file();
    let mut mb = mailbox(12);
    let mut ids = mb.messages.keys().copied();
    let cases = [ids.next().unwrap(), ids.next().unwrap(), ids.next().unwrap()];
    let other = ids.find(|id| mb.message(*id).unwrap().body.text.len() > INLINE_MAX).unwrap();
    let calendar = |method| {
        let lines = "X-NOTE:Routine planning calendar.\r\n";
        let pad = lines.repeat(INLINE_MAX / lines.len() + 1);
        format!("BEGIN:VCALENDAR\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\n{pad}END:VEVENT\r\nEND:VCALENDAR\r\n").into_bytes()
    };
    for (id, method) in cases.into_iter().zip(["REQUEST", "PUBLISH", "REQUEST"]) {
        let m = mb.message_mut(id).unwrap();
        m.server_attachments = None;
        m.attachments_changed_here = None;
        m.attachments = vec![Attachment::new("calendar.ics", "text/calendar", calendar(method))];
    }
    mb.message_mut(cases[2]).unwrap().attachments.push(Attachment::new("agenda.pdf", "application/pdf", vec![7; 64]));
    let clips = |mb: &Mailbox| cases.map(|id| crate::columns::has_files(mb.message(id).unwrap()));
    assert_eq!(clips(&mb), [false, true, true]);

    save(&path, &mb).unwrap();
    clear_cache();
    let mut session = session_without_bodies(&path);
    assert!(cases.iter().all(|id| !session.mailbox.message(*id).unwrap().attachments[0].is_loaded()));
    assert_eq!(clips(&session.mailbox), [false, true, true]);
    for id in cases {
        assert!(session.load_where(id, |_| true).unwrap());
    }
    assert_eq!(clips(&session.mailbox), [false, true, true]);

    session.loaded_budget = 1;
    assert!(session.load_where(other, |_| true).unwrap());
    assert!(cases.iter().all(|id| !session.mailbox.message(*id).unwrap().attachments[0].is_loaded()));
    assert_eq!(clips(&session.mailbox), [false, true, true]);
    let kinds = cases.map(|id| crate::columns::meeting_mail(&session.mailbox.message(id).unwrap().attachments[0]));
    let request = Some(mailcraft_model::MeetingMail::Request);
    assert_eq!(kinds, [request, None, request], "let go of, the row keeps its mark");
}

/// A mailbox whose index names an oversized invitation on disk without classifying it.
fn old_index_invitation(path: &Path) -> Id {
    let mut mb = mailbox(2);
    let id = *mb.messages.keys().next().unwrap();
    let mut bytes = b"BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\n".to_vec();
    bytes.resize(crate::session::MAX_CALENDAR_PART + 1, b'x');
    let stored = stash(path, &Digest::of(&bytes), &bytes).unwrap();
    let m = mb.message_mut(id).unwrap();
    m.server_attachments = None;
    m.attachments_changed_here = None;
    // An older index names the bytes on disk without saying whether they are a meeting part.
    m.attachments = vec![Attachment { kept: Some(stored), ..Attachment::new("invite.ics", "text/calendar", Vec::new()) }];
    save(path, &mb).unwrap();
    id
}

#[test]
fn saving_an_oversized_invitation_from_an_old_index_learns_its_paperclip() {
    let tmp = Temp::new("old-calendar-paperclip");
    let path = tmp.file();
    let id = old_index_invitation(&path);
    let mut session = session_without_bodies(&path);
    session.load_for_display(id).unwrap();
    let clip = |s: &Session| {
        let m = s.mailbox.message(id).unwrap();
        assert!(!m.attachments[0].is_loaded());
        crate::columns::has_files(m)
    };
    assert!(clip(&session));
    assert!(session.file_is_current());
    session.run("mail.saveAttachment", &json!({"id": id, "index": 0})).unwrap();
    assert!(!clip(&session));
    assert!(!session.file_is_current());
    session.run("file.save", &json!({})).unwrap();
    clear_cache();
    assert!(!clip(&session_without_bodies(&path)));
}

#[test]
fn undo_and_redo_of_a_flag_keep_the_learned_invitation_classification() {
    use mailcraft_model::FlagStatus;

    let tmp = Temp::new("undo-calendar-paperclip");
    let path = tmp.file();
    let id = old_index_invitation(&path);
    let mut session = session_without_bodies(&path);
    let state = |s: &Session| {
        let m = s.mailbox.message(id).unwrap();
        assert!(!m.attachments[0].is_loaded());
        (m.flag, crate::columns::has_files(m))
    };
    assert_eq!(state(&session), (FlagStatus::None, true));
    session.run("mail.toggleFlag", &json!({"id": id})).unwrap();
    session.run("mail.saveAttachment", &json!({"id": id, "index": 0})).unwrap();
    assert_eq!(state(&session), (FlagStatus::Flagged, false));
    session.run("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&session), (FlagStatus::None, false));
    session.run("edit.redo", &json!({})).unwrap();
    assert_eq!(state(&session), (FlagStatus::Flagged, false));
}

/// #575 review: a file removed from an invitation whose calendar part is on disk: what is left
/// is the meeting's own calendar part, read to know it, so the paperclip goes.
#[test]
fn a_file_removed_from_an_invitation_kept_on_disk_takes_the_paperclip_with_it() {
    let tmp = Temp::new("remove-from-invite");
    let path = tmp.file();
    let mut mb = mailbox(12);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for &id in &ids {
        mb.message_mut(id).unwrap().attachments.clear();
    }
    let invite = ids[3];
    let mut ics = b"BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\n".to_vec();
    ics.extend("X-PAD:0123456789\r\n".repeat(200).bytes());
    ics.extend(b"END:VEVENT\r\nEND:VCALENDAR\r\n");
    let m = mb.message_mut(invite).unwrap();
    m.attachments.push(Attachment::new("agenda.pdf", "application/pdf", vec![7; 64]));
    m.attachments.push(Attachment::new("invite.ics", "text/calendar", ics));
    m.server_attachments = Some(true);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    assert!(!s.mailbox.message(invite).unwrap().attachments[1].is_loaded());
    s.run("mail.removeAttachment", &json!({"id": invite, "index": 0})).unwrap();
    let m = s.mailbox.message(invite).unwrap();
    assert_eq!((crate::columns::sorts_with_files(m), crate::columns::has_files(m), m.attachments_changed_here), (false, false, Some(false)));
}

/// A session whose "Brewing notes" conversation has two messages in `kind`: the newer with
/// "zymurgy" in a short body kept in the file, the older with it in a long body back on disk
/// after a search; conversation view, that search, and the conversation's row clicked (#503).
fn found_on_disk(tmp: &Temp, kind: mailcraft_model::FolderKind) -> (Session, Id, Id) {
    let path = tmp.file();
    let mut mb = mailbox(24);
    let folder = mb.folder_of_kind(mb.accounts[0].id, kind).unwrap();
    let by_subject = |mb: &Mailbox, subject: &str| first_with(mb, |m| m.subject == subject);
    let (newer, older) = (by_subject(&mb, "Message 21"), by_subject(&mb, "Message 7"));
    // Every message in that folder: the search reads the bodies on disk there, newest first.
    let all: Vec<Id> = mb.messages.keys().copied().collect();
    for id in all {
        mb.message_mut(id).unwrap().folder = folder;
    }
    for (id, word) in [(newer, " zymurgy"), (older, "A word: zymurgy.\n")] {
        let m = mb.message_mut(id).unwrap();
        m.subject = "Brewing notes".into();
        m.body.text.push_str(word);
    }
    assert!(mb.message(newer).unwrap().body.text.len() < INLINE_MAX && mb.message(older).unwrap().body.text.len() > INLINE_MAX);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    s.loaded_budget = mb.messages.values().map(|m| body_outside(m)).max().unwrap();
    s.run("folder.select", &json!({"id": folder})).unwrap();
    s.run("view.conversations", &json!({"value": true})).unwrap();
    s.run("view.search", &json!({"query": "zymurgy"})).unwrap();
    let rows = s.rows();
    assert_eq!(rows.iter().find(|r| r.id == newer).map(|r| r.members.clone()), Some(vec![newer, older]), "the window's row has both");
    assert!(s.mailbox.message(older).unwrap().body_is_kept(), "the older one's body went back to disk");
    s.run("mail.select", &json!({"id": newer})).unwrap();
    (s, newer, older)
}

/// What the owner is asked about an agent's call, as the window asks it (`agent_gate::gate`);
/// then, on the owner's yes, the call run for the agent as the window runs it. The agent names the
/// messages of the row it found, as `mail.list` lists them (#620).
fn asked_then_run(s: &mut Session, id: &str, row: Id, mut params: Value) -> String {
    let list = s.run("mail.list", &json!({})).unwrap();
    let item = list["messages"].as_array().and_then(|items| items.iter().find(|m| m["id"] == row).cloned()).unwrap();
    params["ids"] = item["conversation"].clone();
    let (class, what) = match crate::agent::check(s, id, &params, &[]) {
        crate::agent::Verdict::Ask(class, what) => (class, what),
        other => panic!("{other:?}"),
    };
    assert_eq!(crate::agent::check(s, id, &params, &[class]), crate::agent::Verdict::Run);
    s.agent = Some(vec![class]);
    s.run(id, &params).unwrap();
    s.agent = None;
    what
}

#[test]
fn an_agents_delete_for_good_in_a_search_is_asked_about_what_it_deletes() {
    let tmp = Temp::new("agent-for-good");
    let (mut s, newer, older) = found_on_disk(&tmp, mailcraft_model::FolderKind::Deleted);
    let asked = asked_then_run(&mut s, "mail.delete", newer, json!({}));
    let gone = [newer, older].into_iter().filter(|id| s.mailbox.message(*id).is_none()).count();
    assert_eq!((asked.as_str(), gone), ("permanently delete 2 messages (\u{201c}Brewing notes\u{201d}, \u{201c}Brewing notes\u{201d})", 2));
}

#[test]
fn an_agents_move_to_the_outbox_in_a_search_is_asked_about_what_it_sends() {
    let tmp = Temp::new("agent-outbox");
    let (mut s, newer, older) = found_on_disk(&tmp, mailcraft_model::FolderKind::Inbox);
    let outbox = s.mailbox.folder_of_kind(s.mailbox.accounts[0].id, mailcraft_model::FolderKind::Outbox).unwrap();
    let asked = asked_then_run(&mut s, "mail.move", newer, json!({"folder": outbox}));
    let sent = [newer, older].into_iter().filter(|id| s.mailbox.message(*id).is_some_and(|m| m.folder == outbox)).count();
    assert_eq!(
        (asked.as_str(), sent),
        (
            "put 2 messages (\u{201c}Brewing notes\u{201d} from ada@example.org to avery@example.org, and \u{201c}Brewing notes\u{201d} from ada@example.org to avery@example.org) in the Outbox, which sends them",
            2
        )
    );
}

/// Run Rules Now with "body contains" and "delete it" while a message's text kept on
/// disk can't be read just now (a file another program holds, a damaged file): the rule doesn't
/// read MailCraft's own note in its place ("This message's text is unavailable…") as the
/// message's text, as it doesn't the note of a message too large to download, and deletes nothing
/// on it (#566).
#[test]
fn run_rules_now_doesnt_delete_on_the_note_of_a_text_that_couldnt_be_read() {
    let tmp = Temp::new("rule-unreadable");
    let path = tmp.file();
    let mb = mailbox(24);
    save(&path, &mb).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let victim = first_with(&mb, |m| m.body.text.len() > INLINE_MAX);
    assert!(!mb.message(victim).unwrap().body.text.to_lowercase().contains("unavailable"), "its own text hasn't the word");
    assert!(s.mailbox.message(victim).unwrap().body_is_kept());
    let inbox = s.mailbox.inbox().unwrap();
    let id = s.mailbox.alloc_id();
    s.mailbox.rules.push(Rule {
        id,
        name: "Gone".into(),
        enabled: true,
        conditions: vec![Condition::BodyContains(vec!["unavailable".into()])],
        actions: vec![Action::Delete],
        stop: false,
        ..Default::default()
    });
    s.content_source = Some(Arc::new(Unreadable));
    let kept_outside = s.mailbox.messages.values().filter(|m| m.body_is_kept()).count();
    let matched = s.run("rules.run", &json!({"folder": inbox})).unwrap()["matched"].as_u64();
    let left = s.mailbox.messages_in(inbox).count();
    assert!(
        s.mailbox.message(victim).is_some_and(|m| m.folder == inbox),
        "deleted on MailCraft's note in place of its text: matched {matched:?} of {kept_outside} kept on disk, {left} of 24 left in the Inbox"
    );
}

/// Mail set aside with a folder its server deleted is in no mailbox file while it waits to be
/// seen in another folder (#2400). The save that drops its record keeps its content from the
/// sweep; a category renamed meanwhile makes it another message (CodeRabbit on #2401), whose
/// content must be kept too: seen again, it is not fetched again.
#[test]
fn mail_set_aside_with_a_deleted_folder_keeps_its_content_through_a_rename_a_save_and_a_sweep() {
    use mailcraft_model::FolderKind;
    use mailcraft_model::sync::{FolderListing, GraphFolder, GraphMailResult, GraphMessage, MessagePage, ServerMessage};

    use crate::cmd::graph_mail::apply_graph_mail;

    let tmp = Temp::new("set-aside");
    let path = tmp.file();
    let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
    let listing = |folders| GraphMailResult { listing: Some(FolderListing { folders, complete: true }), partial: true, ..Default::default() };
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": "owner@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let take = |s: &mut Session, mut r: GraphMailResult| {
        r.account = account;
        r.email = "owner@example.org".into();
        apply_graph_mail(s, r).unwrap()
    };
    take(
        &mut s,
        listing(vec![
            folder("in", "Inbox", FolderKind::Inbox),
            folder("ar", "Archive", FolderKind::Archive),
            folder("pr", "Projects", FolderKind::Custom),
        ]),
    );
    let color = s.run("category.list", &json!({"account": account})).unwrap()["colors"][0].as_str().unwrap_or("#E74856").to_string();
    s.run("category.set", &json!({"name": "Old", "color": color, "account": account})).unwrap();
    let projects = s.mailbox.folder_by_server(account, "pr").unwrap();
    let file = noise(2400, 9_000);
    let mut m = Message {
        account,
        folder: projects,
        subject: "Plans".into(),
        server: Some(ServerMessage { id: "m1".into(), folder: "pr".into(), read: Some(true), ..Default::default() }),
        read: true,
        categories: vec!["Old".into()],
        ..Default::default()
    };
    m.body.text = long_text(2400);
    m.attachments.push(Attachment::new("plans.bin", "application/octet-stream", file.clone()));
    let id = s.mailbox.add_message(m).unwrap();
    save(&path, &s.mailbox).unwrap();
    clear_cache();
    // Opened again: its file is on disk, not in memory.
    let mut s = session_without_bodies(&path);
    assert!(!s.mailbox.message(id).unwrap().attachments[0].is_loaded());

    // Projects is gone from the listing: its mail is set aside. A category is renamed, then the
    // autosaves and a sweep follow.
    take(&mut s, listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]));
    assert!(s.mailbox.message(id).is_none() && s.mailbox.gone_with_folders.len() == 1);
    s.run("category.rename", &json!({"from": "Old", "to": "New", "account": account})).unwrap();
    // Undo no longer holds the message as it was before the rename (the history is cut short).
    s.forget_history();
    for _ in 0..2 {
        if let Some(m) = s.mailbox.messages.values_mut().next() {
            std::sync::Arc::make_mut(m).read ^= true;
        }
        save(&path, &s.mailbox).unwrap();
    }
    sweep(&path, Duration::ZERO).unwrap();
    assert!(blob_file(&path, &file).exists(), "the content of mail set aside is kept");

    // Seen in the Archive: the same message, renamed, with its file.
    let there = GraphMessage {
        server: ServerMessage { id: "m1".into(), folder: "ar".into(), read: Some(true), ..Default::default() },
        subject: "Plans".into(),
        ..Default::default()
    };
    let page = MessagePage { folder: "ar".into(), messages: vec![there], ..Default::default() };
    take(&mut s, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    let back = s.mailbox.message(id).unwrap();
    assert!(!back.unfetched && back.categories == ["New"]);
    clear_cache();
    assert_eq!(s.content(id, crate::Part::Attachment(0)).unwrap().as_slice(), file.as_slice());
}

/// CodeRabbit on #2401: mail a listing sets aside on its own (Send/Receive takes it in without a
/// command) keeps its content through the saves and a sweep, after the server's word made it
/// another message.
#[test]
fn mail_set_aside_by_a_listing_taken_without_a_command_keeps_its_content_through_a_sweep() {
    use mailcraft_model::FolderKind;
    use mailcraft_model::sync::{FolderListing, GraphFolder, GraphMailResult, GraphMessage, MessagePage, ServerMessage};

    use crate::cmd::graph_mail::apply_graph_mail;

    let tmp = Temp::new("set-aside-direct");
    let path = tmp.file();
    let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
    let listing = |folders| GraphMailResult { listing: Some(FolderListing { folders, complete: true }), partial: true, ..Default::default() };
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": "owner@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let take = |s: &mut Session, mut r: GraphMailResult| {
        r.account = account;
        r.email = "owner@example.org".into();
        apply_graph_mail(s, r).unwrap()
    };
    take(
        &mut s,
        listing(vec![
            folder("in", "Inbox", FolderKind::Inbox),
            folder("ar", "Archive", FolderKind::Archive),
            folder("pr", "Projects", FolderKind::Custom),
        ]),
    );
    let projects = s.mailbox.folder_by_server(account, "pr").unwrap();
    let file = noise(2401, 9_000);
    let mut m = Message {
        account,
        folder: projects,
        subject: "Plans".into(),
        server: Some(ServerMessage { id: "m1".into(), folder: "pr".into(), read: Some(true), ..Default::default() }),
        read: true,
        ..Default::default()
    };
    m.body.text = long_text(2401);
    m.attachments.push(Attachment::new("plans.bin", "application/octet-stream", file.clone()));
    let id = s.mailbox.add_message(m).unwrap();
    save(&path, &s.mailbox).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    // What the owner did since the save, held by Undo: a copy of the message that no file names.
    s.run("mail.markUnread", &json!({"ids": [id]})).unwrap();
    // Projects is gone from the listing, taken in without a command; Undo is let go of.
    take(&mut s, listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]));
    assert!(s.mailbox.message(id).is_none() && s.mailbox.gone_with_folders.len() == 1);
    s.forget_history();
    for _ in 0..2 {
        if let Some(m) = s.mailbox.messages.values_mut().next() {
            std::sync::Arc::make_mut(m).read ^= true;
        }
        save(&path, &s.mailbox).unwrap();
    }
    sweep(&path, Duration::ZERO).unwrap();
    assert!(blob_file(&path, &file).exists(), "the content of mail set aside is kept");
    let there = GraphMessage {
        server: ServerMessage { id: "m1".into(), folder: "ar".into(), read: Some(true), ..Default::default() },
        subject: "Plans".into(),
        ..Default::default()
    };
    take(
        &mut s,
        GraphMailResult {
            pages: vec![MessagePage { folder: "ar".into(), messages: vec![there], ..Default::default() }],
            partial: true,
            ..Default::default()
        },
    );
    assert!(!s.mailbox.message(id).unwrap().unfetched);
    // Seen again, it is a new copy no file names yet (CodeRabbit on #2401): a sweep before the
    // next save, after another change to it from the server, leaves its content alone.
    if let Some(m) = s.mailbox.messages.get_mut(&id) {
        std::sync::Arc::make_mut(m).pinned ^= true;
    }
    sweep(&path, Duration::ZERO).unwrap();
    assert!(blob_file(&path, &file).exists(), "the content of mail seen again is kept until a save names it");
    clear_cache();
    assert_eq!(s.content(id, crate::Part::Attachment(0)).unwrap().as_slice(), file.as_slice());
}

/// #2939 review: arranged by Attachments, a picture found drawn inline stops sorting with files, so
/// the list is built again rather than standing with the row where it was.
#[test]
fn arranged_by_attachments_a_picture_found_drawn_is_built_again() {
    let mut mb = mailbox(12);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    for &id in &ids {
        let m = mb.message_mut(id).unwrap();
        m.attachments.clear();
        m.draft = false;
    }
    let id = ids[3];
    let m = mb.message_mut(id).unwrap();
    m.body.html = Some("<p>Hi <img src=\"cid:p@x.example\"></p>".into());
    m.attachments.push(Attachment { content_id: "p@x.example".into(), ..Attachment::new("p.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec()) });
    let mut s = Session::new(mb);
    s.run("view.sort", &json!({"by": "attachments"})).unwrap();
    let _ = s.rows();
    assert!(crate::columns::sorts_with_files(s.mailbox.message(id).unwrap()));
    let built = s.list_builds();
    let seen = Message::clone(s.mailbox.message(id).unwrap());
    s.note_drawn(id, &seen);
    assert!(!crate::columns::sorts_with_files(s.mailbox.message(id).unwrap()));
    let _ = s.rows();
    assert_eq!(s.list_builds(), built + 1);
}

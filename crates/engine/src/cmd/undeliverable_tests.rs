// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An address a delivery report says doesn't exist is suggested last (#3178), and a report hides
//! nobody.

use mailcraft_model::{Address, Contact, FolderKind, Id, Labeled, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::json;

use crate::Session;

const HOUR: i64 = 3_600;
const REX: &str = "rex@example.org";

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

/// A mailbox with one old message from somebody else of each name asked for here ([`offered`]).
fn session() -> Session {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("Avery Quinn", "avery@lumen.example"), now(), 0);
    for name in ["rex", "rey", "0"] {
        put(&mut s, FolderKind::Inbox, from(&other(name), now() - 9_000 * HOUR));
    }
    s
}

/// Somebody whose address starts with `name`, never written to: after everybody who was, and
/// before an address reported as unknown.
fn other(name: &str) -> String {
    format!("{name}.other@seen.example")
}

fn put(s: &mut Session, kind: FolderKind, mut m: Message) -> Id {
    m.account = s.mailbox.accounts[0].id;
    m.folder = s.mailbox.folder_of_kind(m.account, kind).unwrap();
    let id = s.mailbox.add_message(m).unwrap();
    s.mailbox_changed();
    id
}

/// A message the owner sent, to everybody of `to`.
fn sent(s: &mut Session, message_id: &str, to: &[&str], date: i64) -> Id {
    let m = Message {
        message_id: message_id.into(),
        from: Address::new("Avery Quinn", "avery@lumen.example"),
        to: to.iter().map(|e| Address::new("", *e)).collect(),
        date,
        received: date,
        subject: "Plans".into(),
        ..Default::default()
    };
    put(s, FolderKind::Sent, m)
}

/// The recipient's part of a report: `failed` for good with `status`.
fn failed(address: &str, status: &str) -> String {
    format!("Final-Recipient: rfc822;{address}\r\nAction: failed\r\nStatus: {status}\r\nDiagnostic-Code: smtp;550 {status} not found\r\n")
}

/// A delivery report as an Exchange server writes one, read as mail is, about `original`.
fn report(original: &str, recipients: &str, at: i64) -> Message {
    let padding = "X-Padding: the original is a file of its own, too large for the mailbox file\r\n".repeat(20);
    let raw = format!(
        "From: Microsoft Outlook <MicrosoftExchange0123456789abcdef@lumen.example>\r\n\
         To: avery@lumen.example\r\n\
         Subject: Undeliverable: Plans\r\n\
         Message-ID: <report.{at}@lumen.example>\r\n\
         In-Reply-To: <{original}>\r\n\
         References: <{original}>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/report; report-type=delivery-status; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain; charset=us-ascii\r\n\r\n\
         Delivery has failed to these recipients.\r\n\
         --b\r\nContent-Type: message/delivery-status\r\n\r\n\
         Reporting-MTA: dns;mail.lumen.example\r\n\
         Arrival-Date: Wed, 14 Oct 2026 12:00:00 +0000\r\n\r\n\
         {recipients}\r\n\
         --b\r\nContent-Type: message/rfc822\r\n\r\n\
         {padding}Message-ID: <{original}>\r\nSubject: Plans\r\n\r\nHello\r\n\
         --b--\r\n"
    );
    let mut m = mailcraft_mime_model::parse(raw.as_bytes());
    (m.date, m.received) = (at, at);
    m
}

fn from(email: &str, at: i64) -> Message {
    Message { from: Address::new("", email), date: at, received: at, subject: "Hello".into(), ..Default::default() }
}

/// Whether `email` is suggested in the place its mail gives it, not last as one that doesn't exist.
/// It is always suggested.
fn offered(s: &Session, email: &str) -> bool {
    let name = email.split('@').next().unwrap();
    let all = super::compose::suggest(s, name, 20);
    let place = |email: &str| all.iter().position(|x| x.email == email).unwrap_or_else(|| panic!("{email} is hidden"));
    let last = place(email) == all.len() - 1;
    let before = place(email) < place(&other(name));
    assert_ne!(before, last, "last, or before those only seen in mail");
    before
}

/// A mailbox where a message to Rex, sent four hours ago, came back an hour later.
fn bounced() -> Session {
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX, "rey@example.org"], now() - 4 * HOUR);
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - 3 * HOUR));
    s
}

#[test]
fn an_address_reported_as_unknown_is_suggested_last() {
    let mut s = bounced();
    assert!(!offered(&s, REX));
    // Only the one that failed; the other person of the message keeps their place.
    assert!(offered(&s, "rey@example.org"));
    let said = s.run("compose.suggest", &json!({"query": "re"})).unwrap();
    let emails: Vec<&str> = said["suggestions"].as_array().unwrap().iter().map(|x| x["email"].as_str().unwrap()).collect();
    assert_eq!((emails.first(), emails.last(), emails.len()), (Some(&"rey@example.org"), Some(&REX), 4), "{said}");
    // Before it is cut to its length: the last place is not taken from somebody else.
    assert!(!super::compose::suggest(&s, "re", 3).iter().any(|x| x.email == REX));
    // A contact of that address is last too, a favorite or not, and stays a contact.
    s.mailbox.add_contact(Contact { display_name: "Rex Hale".into(), emails: vec![Labeled::new("work", REX)], favorite: true, ..Default::default() });
    s.mailbox_changed();
    assert!(!offered(&s, REX));
    assert_eq!(super::compose::suggest(&s, "hale", 20).len(), 1);
    // The search box has their mail in its place, and the address can still be written to.
    assert_eq!(crate::cmd::view::search_suggestions(&s, "to:rex", 6)[0].address.as_deref(), Some(REX));
    s.run("mail.new", &json!({"to": REX, "subject": "Hi"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
}

#[test]
fn every_status_that_says_unknown_counts_and_no_other() {
    for (status, hidden) in
        [("5.1.1", true), ("5.1.10", true), ("5.1.1 (bad mailbox)", true), ("5.2.2", false), ("4.1.1", false), ("5.1.100", false), ("5.7.1", false)]
    {
        let mut s = session();
        sent(&mut s, "one@lumen.example", &[REX], now() - 4 * HOUR);
        put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, status), now() - 3 * HOUR));
        assert_eq!(!offered(&s, REX), hidden, "{status}");
    }
    // Delayed is not failed, whatever the status.
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX], now() - 4 * HOUR);
    let delayed = failed(REX, "5.1.1").replace("Action: failed", "Action: delayed");
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &delayed, now() - 3 * HOUR));
    assert!(offered(&s, REX));
}

#[test]
fn a_forged_report_hides_nobody() {
    let unknown = failed(REX, "5.1.1");
    // About a message that was never sent.
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX], now() - 4 * HOUR);
    put(&mut s, FolderKind::Inbox, report("made-up@lumen.example", &unknown, now() - 3 * HOUR));
    assert!(offered(&s, REX));
    // About one that was sent, but not to Rex.
    sent(&mut s, "two@lumen.example", &["mallory@example.net"], now() - 4 * HOUR);
    put(&mut s, FolderKind::Inbox, report("two@lumen.example", &unknown, now() - 3 * HOUR));
    assert!(offered(&s, REX));
    // About one that only arrived, or is only being written.
    let arrived =
        Message { message_id: "three@example.net".into(), to: vec![Address::new("", REX)], ..from("mallory@example.net", now() - 4 * HOUR) };
    put(&mut s, FolderKind::Inbox, arrived.clone());
    put(&mut s, FolderKind::Drafts, Message { draft: true, ..arrived });
    put(&mut s, FolderKind::Inbox, report("three@example.net", &unknown, now() - 3 * HOUR));
    assert!(offered(&s, REX));
    // A true one, but in Junk E-mail.
    put(&mut s, FolderKind::Junk, report("one@lumen.example", &unknown, now() - 3 * HOUR));
    assert!(offered(&s, REX));
    // One said to have arrived years from now, which no later mail could ever answer.
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &unknown, now() + 3_650 * 24 * HOUR));
    assert!(offered(&s, REX));
    // Somebody else that message went to can write a report as good as a server's: that puts Rex
    // last (`offered` finds him), and only while the message is new.
    let mut s = session();
    let forge = |s: &mut Session, about: &str, at: i64| {
        put(s, FolderKind::Inbox, Message { from: Address::new("Mail Delivery", "mallory@example.net"), ..report(about, &unknown, at) });
    };
    sent(&mut s, "old@lumen.example", &[REX, "mallory@example.net"], now() - 30 * 24 * HOUR);
    forge(&mut s, "old@lumen.example", now() - HOUR);
    assert!(offered(&s, REX), "about a message of a month ago");
    sent(&mut s, "new@lumen.example", &[REX, "mallory@example.net"], now() - 4 * HOUR);
    forge(&mut s, "old@lumen.example", now() - HOUR);
    assert!(offered(&s, REX));
    forge(&mut s, "new@lumen.example", now() - HOUR);
    assert!(!offered(&s, REX));
}

/// A server that can't reach the recipient's keeps trying for days before it says so.
#[test]
fn a_report_counts_within_a_week_of_the_message() {
    let week = 7 * 24 * HOUR;
    for (after, counts) in [(5 * 24 * HOUR, true), (week, true), (week + 1, false)] {
        let mut s = session();
        sent(&mut s, "one@lumen.example", &[REX], now() - after);
        put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now()));
        assert_eq!(!offered(&s, REX), counts, "{after}");
    }
}

/// Whether Rex is last after messages with one `Message-ID`, each to somebody and sent that long
/// from now, and two reports about it: one now, one eight hours on.
fn last_after(copies: &[(&str, i64)]) -> bool {
    let mut s = session();
    for (to, date) in copies {
        sent(&mut s, "one@lumen.example", &[*to], now() + date);
    }
    for at in [now(), now() + 8 * HOUR] {
        put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), at));
    }
    !offered(&s, REX)
}

/// Several messages in Sent Items can carry one `Message-ID`: whichever comes first, an old one
/// takes nothing from the one that failed.
#[test]
fn a_report_counts_for_any_message_of_its_id() {
    let (old, new) = ((REX, -30 * 24 * HOUR), (REX, -HOUR));
    assert!(last_after(&[old, new]) && last_after(&[new, old]));
    // The later report is out of time for this one, the earlier is not.
    assert!(last_after(&[(REX, 4 * HOUR - 7 * 24 * HOUR)]));
}

/// One message has to answer for both: not the date of one and the recipient of another.
#[test]
fn a_report_needs_the_date_and_the_recipient_of_one_message() {
    let (old, mallory) = ((REX, -30 * 24 * HOUR), ("mallory@example.net", -HOUR));
    assert!(!last_after(&[mallory, old]));
    assert!(!last_after(&[old, mallory]));
}

/// A report that doesn't count takes nothing away either: a message it is about is still a sign that
/// the address works; one with a report that does count isn't, nor is another copy of it.
#[test]
fn a_report_out_of_time_does_not_undo_a_later_message() {
    let day = 24 * HOUR;
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX], now() - 30 * day);
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - 29 * day));
    sent(&mut s, "one@lumen.example", &[REX], now() - 15 * day);
    assert!(!offered(&s, REX), "a copy of the message that failed");
    sent(&mut s, "two@lumen.example", &[REX], now() - 20 * day);
    put(&mut s, FolderKind::Inbox, report("two@lumen.example", &failed(REX, "5.1.1"), now() - HOUR));
    assert!(offered(&s, REX));
}

/// A report dated further ahead than is believed counts once the clock has come near enough, with
/// nothing changed in the mailbox.
#[test]
fn a_report_dated_ahead_counts_once_the_clock_is_near() {
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX], now() - 4 * HOUR);
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() + 30 * HOUR));
    assert!(offered(&s, REX));
    s.clock.now = Some(now() + 7 * HOUR);
    assert!(!offered(&s, REX));
}

/// A clock put back is one the counts were not made by: they are made again, with nothing changed in
/// the mailbox.
#[test]
fn a_clock_put_back_has_the_reports_looked_at_again() {
    let mut s = bounced();
    assert!(!offered(&s, REX));
    s.clock.now = Some(now() - 48 * HOUR);
    assert!(offered(&s, REX), "the report is from too far ahead now");
}

/// However many reports answer nothing the owner sent, and however often one is repeated, the
/// one that does answer counts.
#[test]
fn no_number_of_other_reports_keeps_a_true_one_from_counting() {
    let mut s = session();
    let part: String = (0..14).map(|n| format!("Final-Recipient:rfc822;{n}@a.example\nAction:failed\nStatus:5.1.1\n\n")).collect();
    let mut other = from("mallory@example.net", now() - 5 * HOUR);
    other.attachments = report("x@example.net", &failed(REX, "5.1.1"), now()).attachments;
    let status = other.attachments.iter_mut().find(|a| a.mime == "message/delivery-status").unwrap();
    status.data = std::sync::Arc::new(part.into_bytes());
    assert!(status.data.len() <= super::undeliverable::MAX_STATUS_PART);
    sent(&mut s, "one@lumen.example", &["0@a.example", REX], now() - 4 * HOUR);
    for n in 0..=super::compose::MAX_SUGGEST_TRACKED / 14 {
        // Every other one a repeat, about the message that was sent.
        let about = if n % 2 == 0 { format!("{n}@example.net") } else { "one@lumen.example".into() };
        put(&mut s, FolderKind::Inbox, Message { in_reply_to: about, ..other.clone() });
    }
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - 3 * HOUR));
    assert!(!offered(&s, REX) && !offered(&s, "0@a.example"));
}

/// The report is the latest word on the address until something newer than it comes: a message sent
/// before the report arrived, which may yet come back too, is not that.
#[test]
fn a_message_sent_before_the_report_came_does_not_answer_it() {
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX], now() - 4 * HOUR);
    sent(&mut s, "two@lumen.example", &[REX], now() - 3 * HOUR);
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - 2 * HOUR));
    assert!(!offered(&s, REX));
    sent(&mut s, "three@lumen.example", &[REX], now() - HOUR);
    assert!(offered(&s, REX));
}

#[test]
fn mail_from_the_address_after_the_report_brings_it_back() {
    let mut s = bounced();
    put(&mut s, FolderKind::Inbox, from(REX, now() - 5 * HOUR));
    put(&mut s, FolderKind::Junk, from(REX, now() - HOUR));
    assert!(!offered(&s, REX), "mail from before the report, or in Junk E-mail");
    // Moved into Drafts by hand, which doesn't make a draft of it.
    put(&mut s, FolderKind::Drafts, from(REX, now() - HOUR));
    assert!(!offered(&s, REX), "mail in Drafts");
    // When it arrived counts, not the date its sender wrote.
    put(&mut s, FolderKind::Inbox, Message { date: now() - HOUR, ..from(REX, now() - 5 * HOUR) });
    assert!(!offered(&s, REX));
    put(&mut s, FolderKind::Inbox, from("REX@example.org", now() - HOUR));
    assert!(offered(&s, REX));
}

#[test]
fn writing_to_it_again_brings_it_back_until_that_fails_too() {
    let mut s = bounced();
    sent(&mut s, "two@lumen.example", &[REX], now() - 2 * HOUR);
    assert!(offered(&s, REX));
    put(&mut s, FolderKind::Inbox, report("two@lumen.example", &failed(REX, "5.1.1"), now() - HOUR));
    assert!(!offered(&s, REX));
}

/// The clock of the server that reported may be behind this computer's: the message that failed
/// is not a later one to the same address.
#[test]
fn the_message_that_failed_is_never_the_later_one() {
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX], now() - HOUR);
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - HOUR - 30));
    assert!(!offered(&s, REX));
}

/// A report is read from what the mailbox file holds: nothing is brought in from disk for it, and
/// it says the same once the mailbox was saved and opened again.
#[test]
fn a_report_counts_the_same_after_the_mailbox_is_opened_again() {
    let s = bounced();
    let dir = std::env::temp_dir().join(format!("mailcraft-undeliverable-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m.mailcraft");
    crate::store::save(&path, &s.mailbox).unwrap();
    let s = Session::at(crate::store::open(&path).unwrap().mailbox, now(), 0);
    // The content folder is gone: what is asked for now can only come from memory.
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!offered(&s, REX));
    let original = s.mailbox.messages.values().flat_map(|m| &m.attachments).find(|a| a.mime == "message/rfc822").unwrap();
    assert!(!original.is_loaded(), "the original is on disk, and stayed there");
}

/// The parts real servers write, and what a careless or hostile one could.
#[test]
fn a_status_part_is_read_as_it_is_written() {
    use super::undeliverable::unknown_recipients as read;
    let group = |fields: &str| read(format!("Reporting-MTA: dns; mail.example.org\n\n{fields}\n").as_bytes());
    // Folded, in any case, with a comment, a space after the type, or angle brackets; LF or CRLF.
    let folded = "FINAL-RECIPIENT: RFC822;\r\n <Rex@Example.org>\r\nACTION: Failed (for good)\r\nSTATUS:\r\n\t5.1.1 (unknown)\r\n";
    assert_eq!(group(folded), [REX]);
    // Two people in two groups, one of them twice; the last group has no empty line after it.
    let one = |a: &str| format!("Final-Recipient: rfc822; {a}\nAction: failed\nStatus: 5.1.1\n\n");
    let two = [one(REX), one("rey@example.org"), one(REX)].concat();
    assert_eq!(group(two.trim_end()), [REX, "rey@example.org"]);
    // The first of a field given twice; another kind of address; no address; nothing said of why.
    assert!(group("Final-Recipient: rfc822; rex@example.org\nAction: delivered\nAction: failed\nStatus: 5.1.1").is_empty());
    assert!(group("Final-Recipient: x400; /c=gb/s=rex\nAction: failed\nStatus: 5.1.1").is_empty());
    assert!(group("Final-Recipient: rfc822; rex\nAction: failed\nStatus: 5.1.1").is_empty());
    assert!(group("Original-Recipient: rfc822; rex@example.org\nAction: failed\nStatus: 5.1.1").is_empty());
    assert!(group("Final-Recipient: rfc822; rex@example.org\nAction: failed").is_empty());
    // Fields of two groups never make one.
    assert!(group("Final-Recipient: rfc822; rex@example.org\nAction: failed\n\nStatus: 5.1.1").is_empty());
}

#[test]
fn a_part_too_large_for_the_mailbox_file_is_not_read() {
    assert_eq!(super::undeliverable::MAX_STATUS_PART, crate::store::INLINE_MAX);
    let mut s = session();
    sent(&mut s, "one@lumen.example", &[REX], now() - 4 * HOUR);
    let long = failed(REX, "5.1.1").replace("not found", &"not found ".repeat(120));
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &long, now() - 3 * HOUR));
    assert!(offered(&s, REX));
}

proptest::proptest! {
    #[test]
    fn any_bytes_are_read_without_a_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..1200)) {
        let _ = super::undeliverable::unknown_recipients(&bytes);
    }

    #[test]
    fn any_fields_give_only_addresses(
        text in "((Final-Recipient|Action|Status|X)?(:|;| |\t|rfc822;|failed|5\\.1\\.1|a@b\\.example|<|>|\n|\r\n|\u{e9}){0,6}){0,20}"
    ) {
        for address in super::undeliverable::unknown_recipients(text.as_bytes()) {
            assert!(mailcraft_model::is_valid_email(&address));
        }
    }
}

/// A report names the id a message was sent with, also when the server filed its copy under one of
/// its own (#2864).
#[test]
fn a_report_about_a_message_filed_under_another_id_counts() {
    let mut s = session();
    let id = sent(&mut s, "filed@lumen.example", &[REX], now() - 4 * HOUR);
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - 3 * HOUR));
    assert!(offered(&s, REX));
    s.mailbox.message_mut(id).unwrap().sent_id = "one@lumen.example".into();
    s.mailbox_changed();
    assert!(!offered(&s, REX));
}

/// One report names the id it was sent with, another the server's: both are of that message.
#[test]
fn reports_by_either_id_of_a_message_count() {
    let mut s = session();
    let id = sent(&mut s, "filed@lumen.example", &[REX, "rey@example.org"], now() - 4 * HOUR);
    s.mailbox.message_mut(id).unwrap().sent_id = "one@lumen.example".into();
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - 3 * HOUR));
    put(&mut s, FolderKind::Inbox, report("filed@lumen.example", &failed("rey@example.org", "5.1.1"), now() - 2 * HOUR));
    let last = |s: &Session, name: &str| super::compose::suggest(s, name, 20).last().map(|x| x.email.clone());
    assert_eq!((last(&s, "rex").as_deref(), last(&s, "rey").as_deref()), (Some(REX), Some("rey@example.org")));
}

/// Two reports of one message, by either id: one that is out of time doesn't make it a message that
/// arrived.
#[test]
fn a_report_out_of_time_by_the_other_id_does_not_undo_one_that_counts() {
    let mut s = session();
    let id = sent(&mut s, "filed@lumen.example", &[REX], now() - 4 * HOUR);
    s.mailbox.message_mut(id).unwrap().sent_id = "one@lumen.example".into();
    // (By clocks that differ, before it was sent.)
    put(&mut s, FolderKind::Inbox, report("filed@lumen.example", &failed(REX, "5.1.1"), now() - 5 * HOUR));
    assert!(!offered(&s, REX));
    put(&mut s, FolderKind::Inbox, report("one@lumen.example", &failed(REX, "5.1.1"), now() - 4 * HOUR - 8 * 24 * HOUR));
    assert!(!offered(&s, REX));
}

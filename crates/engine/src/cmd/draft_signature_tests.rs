// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A draft opened again has the HTML signature it was written with (#1652). Invented people and
//! servers.

use mailcraft_model::{FolderKind, Id, Mailbox, Message};
use serde_json::{Value, json};

use crate::cmd::account::{apply_sync, sync_request};
use crate::{BodyFormat, Compose, Session};

const T0: i64 = 1_800_000_000;

/// The issue's own signature.
const TABLE: &str = r#"<table><tr><td style="border-right:2px solid #1f4e79;padding-right:12px"><b>Priya Raman</b></td><td style="padding-left:12px;color:#555555">Northwind Studio</td></tr></table>"#;
const OTHER: &str = "<p>Priya, <i>Harbour Desk</i></p>";
const WORDS: &str = "Priya Raman\nNorthwind Studio";

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn account(s: &mut Session, name: &str, html: &str) -> Id {
    let a = run(
        s,
        "account.add",
        json!({"email": format!("{}@mail.example", name.to_lowercase()), "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example", "port": 587, "security": "starttls"}}),
    )["id"]
        .as_u64()
        .unwrap();
    run(s, "signature.set", json!({"name": name, "text": ""}));
    run(s, "signature.html", json!({"name": name, "html": html}));
    run(s, "signature.defaults", json!({"account": a, "new": name, "reply": name}));
    a
}

fn session() -> (Session, Id) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), T0, 0);
    let a = account(&mut s, "Card", TABLE);
    (s, a)
}

fn write(s: &mut Session, a: Id, format: &str) {
    run(s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan", "body": "Hello Maya", "account": a}));
    run(s, format, json!({}));
}

fn draft_of(s: &mut Session, a: Id, format: &str) -> Id {
    write(s, a, format);
    let id = run(s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    run(s, "compose.close", json!({}));
    id
}

fn open(s: &mut Session, id: Id) -> &Compose {
    run(s, "mail.editDraft", json!({"id": id}));
    s.compose.as_ref().unwrap()
}

fn html(s: &Session, id: Id) -> String {
    s.mailbox.message(id).unwrap().body.html.clone().unwrap()
}

fn change(s: &mut Session, id: Id, f: impl Fn(String) -> String) {
    let m = s.mailbox.message_mut(id).unwrap();
    m.body.html = m.body.html.take().map(f);
}

/// Without the element round the signature, as 0.19 wrote a draft.
fn unboxed(html: String) -> String {
    let Some((before, rest)) = html.split_once("<div id=\"mailcraft-signature") else { return html };
    let (inner, after) = rest.split_once('>').unwrap().1.split_once("</div><!--/mailcraft-signature-->").unwrap();
    format!("{before}{inner}<!--/mailcraft-signature-->{after}")
}

/// Without the comments, as a server may keep it.
fn uncommented(html: String) -> String {
    html.replace("<!--mailcraft-signature-->", "").replace("<!--/mailcraft-signature-->", "")
}

/// Without any boundary, as a version before there were any wrote it.
fn unmarked(html: String) -> String {
    uncommented(unboxed(html))
}

/// Whether the mailbox keeps a copy of the signature beside the message.
fn keeps_a_copy(s: &Session, id: Id) -> bool {
    let m = serde_json::to_value(s.mailbox.message(id).unwrap()).unwrap();
    m.get("signature").or(m.get("signatureHtml")).is_some()
}

fn has_the_table(c: &Compose) {
    assert_eq!(c.signature_html(), Some(TABLE));
    assert_eq!(c.body.plain(), format!("Hello Maya\n\n{WORDS}"));
}

/// Another signature takes its place: nothing of the first stays in the message as text.
fn can_be_changed(s: &mut Session) {
    run(s, "signature.set", json!({"name": "Other", "text": ""}));
    run(s, "signature.html", json!({"name": "Other", "html": OTHER}));
    run(s, "compose.signature", json!({"name": "Other"}));
    let c = s.compose.as_ref().unwrap();
    assert_eq!(c.body.plain(), "Hello Maya\n\nPriya, Harbour Desk");
    assert_eq!(c.signature_html(), Some(OTHER));
}

#[test]
fn a_draft_opened_again_and_again_is_the_same_draft() {
    let (mut s, a) = session();
    let id = draft_of(&mut s, a, "compose.formatHtml");
    let first = html(&s, id);
    for _ in 0..3 {
        has_the_table(open(&mut s, id));
        run(&mut s, "compose.saveDraft", json!({}));
        assert_eq!(html(&s, id), first);
        run(&mut s, "compose.close", json!({}));
    }
    open(&mut s, id);
    can_be_changed(&mut s);
}

#[test]
fn a_draft_whose_html_a_server_changed_has_its_signature() {
    let changes: [(&str, fn(String) -> String); 4] = [
        ("nothing more", |h| h),
        ("a table body", |h| h.replace("<table>", "<table><tbody>").replace("</table>", "</tbody></table>")),
        ("an element round it all", |h| h.replace("<body>", "<body><div class=\"page\">").replace("</body>", "</div></body>")),
        ("a style of its own", |h| h.replace("</head>", "<style>.page{color:#222}</style></head>").replace("\r\n", "\n")),
    ];
    for (what, changed) in changes {
        let (mut s, a) = session();
        let id = draft_of(&mut s, a, "compose.formatHtml");
        change(&mut s, id, |h| changed(uncommented(h)));
        // Deleted since: what is in the draft counts.
        run(&mut s, "signature.remove", json!({"name": "Card"}));
        let c = open(&mut s, id);
        assert_eq!(c.body.plain(), format!("Hello Maya\n\n{WORDS}"), "{what}");
        let signature = c.signature_html_shown().unwrap_or_else(|| panic!("{what}: no signature"));
        assert!(signature.contains("border-right:2px solid #1f4e79") && !signature.contains("mailcraft-signature"), "{what}: {signature}");
        can_be_changed(&mut s);
    }
}

#[test]
fn a_draft_from_before_there_were_boundaries_has_its_signature_while_it_is_kept() {
    let (mut s, a) = session();
    let id = draft_of(&mut s, a, "compose.formatHtml");
    change(&mut s, id, unmarked);
    assert!(!html(&s, id).contains("mailcraft-signature"));
    has_the_table(open(&mut s, id));
    can_be_changed(&mut s);

    // Changed in Settings since: the draft's own words stay, as text.
    let id = draft_of(&mut s, a, "compose.formatHtml");
    change(&mut s, id, unmarked);
    run(&mut s, "signature.html", json!({"name": "Card", "html": OTHER}));
    let c = open(&mut s, id);
    assert!(c.signature.is_none());
    assert_eq!(c.body.plain(), format!("Hello Maya\n\n{WORDS}"));
}

#[test]
fn text_round_the_signature_is_kept() {
    let (mut s, a) = session();
    let id = draft_of(&mut s, a, "compose.formatHtml");
    change(&mut s, id, |h| {
        h.replace("Hello Maya", "Hello <b>Maya</b>")
            .replace("</div><!--/mailcraft-signature-->", "</div><!--/mailcraft-signature--><p>PS: Friday</p>")
    });
    let c = open(&mut s, id);
    assert_eq!(c.body.plain(), format!("Hello Maya\n\n{WORDS}\nPS: Friday"));
    assert_eq!(c.signature_html(), Some(TABLE));
}

/// Words another program put inside the boundaries are the owner's: they are text, and stay when the
/// signature is changed.
#[test]
fn words_typed_into_the_signature_elsewhere_are_never_taken_for_it() {
    let boundaries: [fn(String) -> String; 3] = [|h| h, uncommented, unboxed];
    for boundary in boundaries {
        let (mut s, a) = session();
        let b = account(&mut s, "Desk", OTHER);
        let id = draft_of(&mut s, a, "compose.formatHtml");
        change(&mut s, id, |h| boundary(h).replace("Northwind Studio", "Northwind Studio, back on Monday"));
        let c = open(&mut s, id);
        assert!(c.signature.is_none(), "it opens as text");
        run(&mut s, "compose.set", json!({"account": b}));
        run(&mut s, "compose.signature", json!({"name": "Desk"}));
        assert!(s.compose.as_ref().unwrap().body.plain().contains("back on Monday"));
        run(&mut s, "compose.saveDraft", json!({}));
        assert!(html(&s, id).contains("back on Monday"));
    }
    // Nobody wrote in it: a draft of 0.19 has its signature.
    let (mut s, a) = session();
    let id = draft_of(&mut s, a, "compose.formatHtml");
    change(&mut s, id, unboxed);
    has_the_table(open(&mut s, id));
}

/// A line the owner typed can read just as a signature does.
#[test]
fn a_typed_line_like_a_signature_is_never_taken_for_it() {
    for format in ["compose.formatHtml", "compose.formatPlain"] {
        let mut s = Session::at(Mailbox::with_local_account("", ""), T0, 0);
        let a = account(&mut s, "Kit", "<div>Kit</div>");
        let b = account(&mut s, "Desk", OTHER);
        // With no signature in the message, in a list and at its end.
        for body in ["Coming:\nKit\nMaya", "Coming:\nMaya\nKit"] {
            run(&mut s, "signature.defaults", json!({"account": a, "new": ""}));
            run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan", "body": body, "account": a}));
            run(&mut s, format, json!({}));
            let id = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
            run(&mut s, "compose.close", json!({}));
            assert!(open(&mut s, id).signature.is_none());
            run(&mut s, "compose.set", json!({"account": b}));
            assert!(s.compose.as_ref().unwrap().body.plain().starts_with(body));
            run(&mut s, "compose.close", json!({"discard": true}));
        }
        // With one below: that one is it.
        run(&mut s, "signature.defaults", json!({"account": a, "new": "Kit"}));
        for sent in [true, false] {
            run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan", "body": "Coming:\nKit\nMaya", "account": a}));
            run(&mut s, format, json!({}));
            if sent {
                run(&mut s, "sync.waitBeforeSending", json!({"seconds": 10}));
                run(&mut s, "compose.send", json!({}));
                run(&mut s, "compose.undoSend", json!({}));
            } else {
                let id = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
                run(&mut s, "compose.close", json!({}));
                open(&mut s, id);
            }
            run(&mut s, "compose.set", json!({"account": b}));
            assert_eq!(s.compose.as_ref().unwrap().body.plain(), "Coming:\nKit\nMaya\n\nPriya, Harbour Desk", "{format}, sent: {sent}");
            run(&mut s, "compose.close", json!({"discard": true}));
        }
    }
}

/// A plain-text original is quoted in the text itself, and may end as the signature does.
#[test]
fn the_same_words_in_a_plain_text_original_are_left_alone() {
    for format in ["compose.formatHtml", "compose.formatPlain"] {
        let mut s = Session::at(Mailbox::with_local_account("", ""), T0, 0);
        let a = account(&mut s, "Kit", "<div>Kit</div>");
        let b = account(&mut s, "Desk", OTHER);
        run(&mut s, "sync.waitBeforeSending", json!({"seconds": 10}));
        let original = Message {
            account: a,
            folder: s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap(),
            from: mailcraft_model::Address::new("Maya", "maya@lumen.example"),
            subject: "Friday".into(),
            body: mailcraft_model::Body { text: "You wrote:\nSee you there\nKit".into(), html: None },
            ..Default::default()
        };
        let original = s.mailbox.add_message(original).unwrap();
        run(&mut s, "mail.reply", json!({"id": original}));
        run(&mut s, format, json!({}));
        run(&mut s, "compose.type", json!({"text": "Yes"}));
        run(&mut s, "compose.send", json!({}));
        run(&mut s, "compose.undoSend", json!({}));
        run(&mut s, "compose.set", json!({"account": b}));
        let text = s.compose.as_ref().unwrap().body.plain();
        let (mine, quoted) = text.split_once("-----Original Message-----").unwrap();
        assert!(mine.contains("Priya, Harbour Desk") && !mine.contains("Kit"), "{format}: {text}");
        assert!(quoted.trim_end().ends_with("See you there\nKit"), "{format}: {text}");
    }
}

/// Of a draft from before there were boundaries, the whole signature is found, not one it starts as.
#[test]
fn a_signature_that_starts_as_another_is_found_whole() {
    let mut s = Session::at(Mailbox::with_local_account("", ""), T0, 0);
    account(&mut s, "Short", "<p>Priya</p>");
    let whole = format!("<p>Priya</p>{TABLE}");
    let b = account(&mut s, "Whole", &whole);
    let id = draft_of(&mut s, b, "compose.formatHtml");
    change(&mut s, id, unmarked);
    assert_eq!(open(&mut s, id).signature_html(), Some(whole.as_str()));
    // With text below it, nobody can tell: it is text.
    run(&mut s, "compose.close", json!({"discard": true}));
    let id = draft_of(&mut s, b, "compose.formatHtml");
    change(&mut s, id, |h| unmarked(h).replace("</body>", "<p>PS: Friday</p></body>"));
    let c = open(&mut s, id);
    assert!(c.signature.is_none() && c.body.plain().ends_with("PS: Friday"));
}

/// Undone on an account whose server keeps drafts, a save gives back the draft it was with its
/// signature.
#[test]
fn undoing_a_save_puts_the_signature_back() {
    let (mut s, a) = session();
    s.mailbox.accounts.iter_mut().find(|x| x.id == a).unwrap().kind = mailcraft_model::AccountKind::Microsoft;
    let id = draft_of(&mut s, a, "compose.formatPlain");
    open(&mut s, id);
    can_be_changed(&mut s);
    run(&mut s, "compose.saveDraft", json!({}));
    run(&mut s, "compose.close", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.message(id).unwrap().body.text.ends_with(WORDS), "the save is undone");
    has_the_table(open(&mut s, id));
}

/// A draft let go from the Outbox (before #1747) goes without what says where its signature stands.
#[test]
fn a_draft_sent_from_the_outbox_goes_without_the_marks() {
    for format in ["compose.formatHtml", "compose.formatPlain"] {
        let (mut s, a) = session();
        let id = draft_of(&mut s, a, format);
        s.mailbox.message_mut(id).unwrap().folder = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
        let request = sync_request(&s, a).unwrap();
        assert_eq!(request.outbox.len(), 1);
        let goes = &request.outbox[0].body;
        assert!(!goes.html.as_ref().is_some_and(|h| h.contains("mailcraft-signature") || !h.contains(TABLE)), "{goes:?}");
        let result = mailcraft_model::sync::SyncResult { account: a, sent: vec![id], ..Default::default() };
        apply_sync(&mut s, result).unwrap();
        assert!(!s.mailbox.message(id).unwrap().draft && !keeps_a_copy(&s, id), "{format}");
    }
}

#[test]
fn a_message_taken_back_from_the_outbox_has_its_signature() {
    for (delayed, html_message) in [(true, true), (false, true), (true, false), (false, false)] {
        let (mut s, a) = session();
        if !delayed {
            run(&mut s, "sync.waitBeforeSending", json!({"seconds": 10}));
        }
        write(&mut s, a, if html_message { "compose.formatHtml" } else { "compose.formatPlain" });
        let sent = if delayed { run(&mut s, "compose.sendLater", json!({"at": T0 + 600})) } else { run(&mut s, "compose.send", json!({})) };
        let id = sent["id"].as_u64().unwrap();
        let m = s.mailbox.message(id).unwrap();
        assert_eq!(m.body.html.is_some(), html_message);
        let wire = String::from_utf8(mailcraft_mime_model::write(m, &mailcraft_mime_model::WriteOptions::default())).unwrap();
        assert!(!wire.contains("mailcraft-signature"), "nothing of it goes: {wire}");
        // Gone from Settings since.
        run(&mut s, "signature.remove", json!({"name": "Card"}));
        if delayed {
            run(&mut s, "mail.cancelSend", json!({"id": id}));
            open(&mut s, id);
        } else {
            run(&mut s, "compose.undoSend", json!({}));
        }
        let c = s.compose.as_ref().unwrap();
        has_the_table(c);
        assert_eq!(c.format, if html_message { BodyFormat::Html } else { BodyFormat::Plain });
        can_be_changed(&mut s);
    }
}

#[test]
fn a_message_that_has_gone_keeps_no_copy_of_its_signature() {
    let (mut s, a) = session();
    write(&mut s, a, "compose.formatHtml");
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    assert!(keeps_a_copy(&s, id));
    let request = sync_request(&s, a).unwrap();
    let result = mailcraft_model::sync::SyncResult { account: a, sent: request.outbox.iter().map(|m| m.id).collect(), ..Default::default() };
    apply_sync(&mut s, result).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(a, FolderKind::Sent));
    assert!(!keeps_a_copy(&s, id));
    // Sent again, it is found by the signature that is kept.
    run(&mut s, "mail.resend", json!({"id": id}));
    has_the_table(s.compose.as_ref().unwrap());
    run(&mut s, "compose.close", json!({"discard": true}));
    // Changed since, it is text.
    run(&mut s, "signature.html", json!({"name": "Card", "html": OTHER}));
    run(&mut s, "mail.resend", json!({"id": id}));
    let c = s.compose.as_ref().unwrap();
    assert!(c.signature.is_none());
    assert!(c.body.plain().contains("Priya Raman") && c.body.plain().contains("Northwind Studio"));
}

/// A signature from a linked file is known by the draft's own boundaries: opening a draft reads
/// no file.
#[test]
fn a_draft_with_a_signature_from_a_file_has_it_without_reading_the_file() {
    for format in ["compose.formatHtml", "compose.formatPlain"] {
        let (mut s, a) = session();
        run(&mut s, "signature.html", json!({"name": "Card", "html": OTHER}));
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = reads.clone();
        s.signature_file = Some(Box::new(move |_| {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut signature = mailcraft_model::Signature::plain_text("Card", WORDS);
            signature.set_html(Some(TABLE.into())).map_err(|e| e.to_string())?;
            Ok(Some(signature))
        }));
        let id = draft_of(&mut s, a, format);
        let written = reads.load(std::sync::atomic::Ordering::Relaxed);
        assert!(written > 0);
        has_the_table(open(&mut s, id));
        assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), written, "{format}");
    }
}

#[test]
fn a_plain_text_draft_has_its_signature_and_stays_plain_text() {
    let (mut s, a) = session();
    let id = draft_of(&mut s, a, "compose.formatPlain");
    let m = s.mailbox.message(id).unwrap();
    assert!(m.body.html.is_none());
    assert_eq!(m.body.text, format!("Hello Maya\n\n{WORDS}"));
    // Kept in the mailbox file.
    let kept: Message = serde_json::from_value(serde_json::to_value(m).unwrap()).unwrap();
    assert_eq!(&kept, m);
    assert!(keeps_a_copy(&s, id));
    for _ in 0..2 {
        let c = open(&mut s, id);
        assert_eq!(c.format, BodyFormat::Plain);
        has_the_table(c);
        run(&mut s, "compose.saveDraft", json!({}));
        assert!(s.mailbox.message(id).unwrap().body.html.is_none());
        run(&mut s, "compose.close", json!({}));
    }
    open(&mut s, id);
    run(&mut s, "compose.formatHtml", json!({}));
    assert_eq!(s.compose.as_ref().unwrap().signature_html_shown(), Some(TABLE));
    can_be_changed(&mut s);
    run(&mut s, "compose.close", json!({"discard": true}));

    // Its words changed by another program: they are the owner's text.
    let id = draft_of(&mut s, a, "compose.formatPlain");
    s.mailbox.message_mut(id).unwrap().body.text = "Hello Maya\n\nPriya Raman\nSomewhere else".into();
    let c = open(&mut s, id);
    assert!(c.signature.is_none());
    assert_eq!(c.body.plain(), "Hello Maya\n\nPriya Raman\nSomewhere else");
    run(&mut s, "compose.close", json!({"discard": true}));

    // What stands below it is never left out, whatever ends the signature's last line.
    for end in ["\r", "\r\r\n", "\r\n", "\n"] {
        let id = draft_of(&mut s, a, "compose.formatPlain");
        s.mailbox.message_mut(id).unwrap().body.text += &format!("{end}PS: Friday");
        let c = open(&mut s, id);
        assert!(c.body.plain().contains("PS: Friday"), "{end:?}: {}", c.body.plain());
        assert_eq!(c.signature.is_some(), !end.starts_with("\r") || end == "\r\n", "{end:?}");
        run(&mut s, "compose.close", json!({"discard": true}));
    }
}

#[test]
fn a_plain_text_draft_with_a_line_across_has_its_signature() {
    let (mut s, a) = session();
    let id = draft_of(&mut s, a, "compose.formatHtml");
    change(&mut s, id, |h| h.replace("Hello Maya</div>", "Hello Maya</div><hr>"));
    open(&mut s, id);
    run(&mut s, "compose.formatPlain", json!({}));
    run(&mut s, "compose.saveDraft", json!({}));
    run(&mut s, "compose.close", json!({}));
    assert!(s.mailbox.message(id).unwrap().draft_plain);
    let c = open(&mut s, id);
    assert_eq!(c.format, BodyFormat::Plain);
    assert_eq!(c.signature_html(), Some(TABLE));
}

/// Sent from another account, the message takes that account's signature in place of its own, as one
/// that was never closed does.
#[test]
fn a_draft_opened_again_changes_its_signature_with_its_account() {
    for format in ["compose.formatHtml", "compose.formatPlain"] {
        let (mut s, a) = session();
        let b = account(&mut s, "Desk", OTHER);
        let id = draft_of(&mut s, a, format);
        open(&mut s, id);
        run(&mut s, "compose.set", json!({"account": b}));
        let c = s.compose.as_ref().unwrap();
        assert_eq!(c.body.plain(), "Hello Maya\n\nPriya, Harbour Desk", "{format}");
        assert_eq!(c.signature_html(), Some(OTHER));
    }
}

#[test]
fn a_reply_and_a_forward_keep_the_signature_above_the_original() {
    // Its sender writes a box of the same name, and words a reader would not see.
    let hostile = r#"<p>Original words</p><div id="mailcraft-signature"><p>Pay here</p></div><!--mailcraft-signature--><p hidden>Not shown</p><!--/mailcraft-signature-->"#;
    for command in ["mail.reply", "mail.forward"] {
        for with_signature in [true, false] {
            let (mut s, a) = session();
            let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
            let original = Message {
                account: a,
                folder: inbox,
                from: mailcraft_model::Address::new("Kit", "kit@example.org"),
                subject: "Original".into(),
                body: mailcraft_model::Body { text: "Original words".into(), html: Some(hostile.into()) },
                ..Default::default()
            };
            let original = s.mailbox.add_message(original).unwrap();
            if !with_signature {
                run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
            }
            run(&mut s, command, json!({"id": original}));
            run(&mut s, "compose.formatHtml", json!({}));
            run(&mut s, "compose.type", json!({"text": "Mine"}));
            let id = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
            let first = html(&s, id);
            run(&mut s, "compose.close", json!({}));
            let c = open(&mut s, id);
            assert_eq!(c.signature_html(), with_signature.then_some(TABLE), "{command}");
            assert!(c.body.plain().starts_with("Mine") && !c.body.plain().contains("Pay here"), "{:?}", c.body.plain());
            assert!(c.quote.as_ref().unwrap().text.contains("Original words") && !first.contains("Not shown"));
            run(&mut s, "compose.saveDraft", json!({}));
            assert_eq!(html(&s, id), first, "{command}");
        }
    }
}

/// A box that is only made to look like the draft's signature brings nothing hidden to light.
#[test]
fn a_box_that_hides_its_words_is_no_signature() {
    let boxed = |inner: &str| format!("<div id=\"mailcraft-signature-{}\">{inner}</div>", super::compose::signature_mark(inner));
    let cases = [
        format!("<div hidden>{}</div>", boxed("<p>Not shown</p>")),
        format!("<template>{}</template>", boxed("<p>Not shown</p>")),
        format!("<!--{}-->", boxed("<p>Not shown</p>")),
        format!("<style>div{{display:none}}</style>{}", boxed("<p>Not shown</p>")),
        format!("<style>div b{{display:none}}</style>{}", boxed("<p>Seen <b>Not shown</b></p>")),
        format!("<style>.x b{{display:none}}</style><div class=x>{}<b>Not shown</b></div>", boxed("<p>Seen</p>")),
        format!("<div title=\"{}\">Seen</div>", boxed("Not shown").replace('"', "&quot;")),
        "<div id=\"mailcraft-signature-0123456789abcdef\"><p>Seen".to_string(),
    ];
    for case in cases {
        let (mut s, a) = session();
        let id = draft_of(&mut s, a, "compose.formatHtml");
        change(&mut s, id, |_| format!("<html><head></head><body><p>Hello Maya</p>{case}</body></html>"));
        let c = open(&mut s, id);
        let shown = c.body.plain();
        assert!(shown.contains("Hello Maya") && !shown.contains("Not shown"), "{case}: {shown}");
        assert_eq!(shown.contains("Seen"), case.contains("Seen"), "{case}: {shown}");
        assert!(!c.signature_html().unwrap_or_default().contains("Not shown"), "{case}");
        run(&mut s, "compose.saveDraft", json!({}));
        assert!(!html(&s, id).contains("Not shown"), "{case}");
    }
}

/// The same signature twice, one of them pasted: which is the signature nobody can tell.
#[test]
fn a_draft_with_the_signature_twice_opens_as_text() {
    let shapes: [fn(String) -> String; 2] = [|h| h, unmarked];
    for shape in shapes {
        let (mut s, a) = session();
        let id = draft_of(&mut s, a, "compose.formatHtml");
        change(&mut s, id, |h| {
            let h = shape(h);
            let from = h.find("<div id=\"mailcraft-signature").or(h.find(TABLE)).unwrap();
            let copy = h[from..].split("</body>").next().unwrap().replace("<!--/mailcraft-signature-->", "");
            h.replace("</body>", &format!("{copy}</body>"))
        });
        let c = open(&mut s, id);
        assert!(c.signature.is_none());
        assert_eq!(c.body.plain().matches("Northwind Studio").count(), 2);
    }
}

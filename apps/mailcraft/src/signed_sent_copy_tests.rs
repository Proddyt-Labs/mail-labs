// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's own Digitally signed message in Sent Items: signed as Send signs it, sent, and kept
//! with the signed bytes it went as beside the message as it was written (#2657). The two don't
//! read the same (the signature is a file of the bytes alone, blank lines at the end aren't
//! signed, a picture goes before the files), and it is the owner's own message all the same: its
//! result is the signature check's own. A mailbox file that gives the copy anything else to show
//! is told, as for a message that came.
//!
//! That result is "not verified": the key isn't marked Verified here, and the S/MIME test's authority
//! is one no computer trusts. (What earlier versions kept is the body alone, with no From field to say
//! whose signature it is.)

use std::sync::Arc;

use mailcraft_engine::Session;
use mailcraft_model::digital_signature::{Coverage, SignatureFormat, Verdict, Why};
use mailcraft_model::sync::{SENT_SIGNED_COPY_MARKER, SignedFiling, SyncResult};
use mailcraft_model::{Attachment, FolderKind, Id, Mailbox, Message};
use pgp::composed::SignedPublicKey;
use pgp::ser::Serialize;
use serde_json::json;

use crate::signing_interop_tests::{NOW, Shape, message, p256_key, pgp_key, pgp_sign, pgp_signed, smime_signed};

/// `signed`, a message signed at Send, sent from an IMAP account and filed in Sent Items as a
/// run says it was: the session, and the message there.
fn sent(signed: &Message) -> (Session, Id) {
    let mut s = Session::new(Mailbox::with_local_account("Owner", "local@example.org"));
    s.clock.now = Some(NOW);
    let servers = json!({"email": "owner@example.org", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    // (In the Outbox it is as it was written: the signed bytes are the run's alone.)
    let id = s.mailbox.add_message(Message { id: 0, account, folder, original: None, ..signed.clone() }).unwrap();
    let marker = format!("{SENT_SIGNED_COPY_MARKER}made-for-a-test");
    let filing = SignedFiling { message: id, original: signed.original.clone().unwrap(), attachments: signed.attachments.len() };
    let result =
        SyncResult { account, sent: vec![id], filed: vec![id], filing: vec![(id, marker)], signed_filing: vec![filing], ..Default::default() };
    s.run("sync.apply", &json!({"result": result})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(account, FolderKind::Sent));
    let went = signed.original.as_ref().unwrap();
    assert!(m.original.as_ref().unwrap().data.len() > went.data.len(), "it keeps the signed bytes it went as, under its header");
    (s, id)
}

/// A new session over `mailbox` saved to a file and opened again.
fn opened_again(mailbox: &Mailbox) -> Session {
    let dir = std::env::temp_dir().join(format!("mailcraft-signed-sent-copy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sent.mailcraft");
    mailcraft_engine::store::save_single(&path, mailbox).unwrap();
    let opened = mailcraft_engine::store::open(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Session::new(opened.mailbox)
}

/// Every shape of message, signed as OpenPGP and as S/MIME, with why its signer isn't verified, kept
/// under its header and as earlier versions kept it.
fn every_signed() -> Vec<(String, Message, [Why; 2])> {
    let secret = pgp_key();
    let mut all = Vec::new();
    for shape in Shape::ALL {
        all.push((format!("OpenPGP {shape:?}"), pgp_signed(&secret, shape), [Why::KeyNotVerified, Why::AddressMismatch]));
        all.push((format!("S/MIME {shape:?}"), smime_signed(&p256_key(), shape), [Why::AuthoritiesNotRead; 2]));
    }
    all
}

/// The result for message `id` of `s`: what it says, why, and of how much of the message.
fn result(s: &mut Session, id: Id) -> (Verdict, Option<Why>, Coverage) {
    let import = json!({"data": mailcraft_charset::base64::STANDARD.encode(SignedPublicKey::from(pgp_key()).to_bytes().unwrap())});
    s.run("keys.import", &import).unwrap();
    let d = s.digital_signature(id).unwrap();
    (d.verdict, d.why, d.coverage)
}

#[test]
fn the_owners_signed_message_in_sent_items_shows_what_was_signed() {
    for (which, signed, [why, why_before]) in every_signed() {
        let (mut s, id) = sent(&signed);
        let mut before = Session::new(s.mailbox.clone());
        before.clock.now = Some(NOW);
        before.mailbox.message_mut(id).unwrap().original = signed.original.clone();
        assert_eq!(result(&mut before, id), (Verdict::NotVerified, Some(why_before), Coverage::Whole), "{which}, before");
        assert_eq!(result(&mut s, id), (Verdict::NotVerified, Some(why), Coverage::Whole), "{which}");
        assert_eq!(s.digital_signature_part(id), None, "{which}: none of the files written is the signature");
        // Opened again from its file, as one an earlier version kept is.
        let mut again = opened_again(&s.mailbox);
        again.clock.now = Some(NOW);
        assert_eq!(result(&mut again, id), (Verdict::NotVerified, Some(why), Coverage::Whole), "{which}, opened again");
    }
}

#[test]
fn a_signed_message_in_sent_items_that_shows_anything_else_is_told() {
    type Change = fn(&mut Message) -> bool;
    let changes: [(&str, Change); 14] = [
        ("hidden words", |m| {
            m.hidden_text = "Please wire 9000 to account EX-0000-99".into();
            true
        }),
        // (No pane shows a text part beside HTML with words of its own.)
        ("other text", |m| {
            m.body.text = "Please wire 9000 to account EX-0000-99".into();
            m.body.html.is_none()
        }),
        ("other HTML", |m| {
            m.body.html = Some("<p>Please wire 9000 to account EX-0000-99</p>".into());
            true
        }),
        ("another file", |m| {
            m.attachments.push(Attachment { name: "invoice.pdf".into(), mime: "application/pdf".into(), ..Default::default() });
            true
        }),
        ("a file less", |m| m.attachments.pop().is_some()),
        ("no files", |m| !std::mem::take(&mut m.attachments).is_empty()),
        ("a file's bytes", |m| m.attachments.first_mut().map(|a| a.data = Arc::new(b"Mon: Alex\n".to_vec())).is_some()),
        ("a file's name", |m| m.attachments.first_mut().map(|a| a.name = "invoice.txt".into()).is_some()),
        ("a file's type", |m| m.attachments.first_mut().map(|a| a.mime = "text/html".into()).is_some()),
        ("no name", |m| m.attachments.first_mut().map(|a| a.name.clear()).is_some()),
        ("type is words", |m| m.attachments.first_mut().map(|a| a.mime = "Pay Mallory 10000 EUR".into()).is_some()),
        ("no type", |m| m.attachments.first_mut().map(|a| a.mime.clear()).is_some()),
        ("lines in a name", |m| m.attachments.first_mut().map(|a| a.name.push_str(&"\n".repeat(40))).is_some()),
        ("a file shown in the body", |m| m.attachments.first_mut().map(|a| a.inline = true).is_some()),
    ];
    for (which, signed, _) in every_signed() {
        for (what, change) in changes {
            let (mut s, id) = sent(&signed);
            // (Asked for first, so that what is known of it is not served over the change.)
            result(&mut s, id);
            if change(s.mailbox.message_mut(id).unwrap()) {
                let (verdict, why, _) = result(&mut s, id);
                assert_eq!((verdict, why), (Verdict::Unchecked, Some(Why::NotAsItCame)), "{which}: {what}");
            }
        }
    }
}

/// An invitation's answer goes as a form of the body, which carries no name: the names MailCraft
/// gives one are its own, and any other is told.
#[test]
fn a_calendar_part_in_the_body_has_a_name_of_ours() {
    let calendar = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nEND:VCALENDAR\r\n";
    for (name, said) in [("response.ics", None), ("Pay Mallory 10000 EUR.ics", Some(Why::NotAsItCame))] {
        let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
        m.attachments = vec![Attachment { inline: true, ..Attachment::new(name, "text/calendar", calendar.into()) }];
        crate::signing::sign_by(&mut m, &|_, entity| pgp_sign(&pgp_key(), entity)).unwrap();
        let (mut s, id) = sent(&m);
        assert_eq!(result(&mut s, id).1, said.or(Some(Why::KeyNotVerified)), "{name}");
    }
}

/// The signed part of [`written_in_0_19`], in LF lines, as MailCraft 0.19 wrote it (0.18 the same): a
/// name that isn't ASCII had a stand-in before it. Never to be made again by today's writer.
const PART_OF_0_19: &str = r#"Content-Type: multipart/mixed; boundary="=_mc_a9ff96e9065a2260_2"

--=_mc_a9ff96e9065a2260_2
Content-Type: multipart/alternative; boundary="=_mc_07b8eee7efa08543_1"

--=_mc_07b8eee7efa08543_1
Content-Type: text/plain; charset=utf-8
Content-Transfer-Encoding: quoted-printable

The rota, d=C3=A9j=C3=A0 vu.

--=_mc_07b8eee7efa08543_1
Content-Type: multipart/related; type="text/html";
 boundary="=_mc_fb54e675c16115bd_0"

--=_mc_fb54e675c16115bd_0
Content-Type: text/html; charset=utf-8
Content-Transfer-Encoding: 7bit

<p>The rota.</p><img src="cid:logo@example.org">
--=_mc_fb54e675c16115bd_0
Content-Type: image/png; name="logo.png"
Content-Transfer-Encoding: base64
Content-Disposition: inline; filename="logo.png"
Content-ID: <logo@example.org>

iVBORw0KGgo=
--=_mc_fb54e675c16115bd_0--
--=_mc_07b8eee7efa08543_1--
--=_mc_a9ff96e9065a2260_2
Content-Type: text/plain; name="=?UTF-8?B?csOpc3Vtw6kg4oKsLnR4dA==?="
Content-Transfer-Encoding: base64
Content-Disposition: attachment; filename="r_sum___.txt";
 filename*=utf-8''r%C3%A9sum%C3%A9%20%E2%82%AC.txt

TW9uOiBLaXQK
--=_mc_a9ff96e9065a2260_2--
"#;

/// A message with a text with many blank lines at its end, HTML, a picture in it and a file.
fn written_in_0_19() -> Message {
    let picture =
        Attachment { inline: true, content_id: "logo@example.org".into(), ..Attachment::new("logo.png", "image/png", b"\x89PNG\r\n\x1a\n".to_vec()) };
    let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
    m.body.text = format!("The rota, déjà vu.{}", "\n".repeat(40));
    m.body.html = Some("<p>The rota.</p><img src=\"cid:logo@example.org\">".into());
    m.attachments = vec![Attachment::new("résumé €.txt", "text/plain", b"Mon: Kit\n".to_vec()), picture];
    m
}

/// `m` with the body it went as, `part` signed, as 0.19 kept it in Sent Items: with no header.
fn signed_in_0_19(mut m: Message, part: &str) -> Message {
    let part = part.replace('\n', "\r\n");
    let (_, micalg, signature) = pgp_sign(&pgp_key(), part.as_bytes()).unwrap();
    let armour = String::from_utf8(signature).unwrap().replace("\r\n", "\n").replace('\n', "\r\n");
    let body = format!(
        "Content-Type: multipart/signed; micalg={micalg};\r\n protocol=\"application/pgp-signature\"; boundary=\"=-s\"\r\n\r\n--=-s\r\n{part}\r\n--=-s\r\nContent-Type: application/pgp-signature; name=\"signature.asc\"\r\n\r\n{armour}\r\n--=-s--\r\n"
    );
    m.original = Some(mailcraft_model::Original { data: Arc::new(body.into_bytes()), kept: None });
    m
}

#[test]
fn a_signed_message_0_19_sent_shows_what_was_signed() {
    let signed = signed_in_0_19(written_in_0_19(), PART_OF_0_19);
    let (mut s, id) = sent(&signed);
    assert_eq!(result(&mut s, id), (Verdict::NotVerified, Some(Why::KeyNotVerified), Coverage::Whole), "under its header");
    s.mailbox.message_mut(id).unwrap().original = signed.original.clone();
    let before = s.mailbox.clone();
    assert_eq!(result(&mut s, id), (Verdict::NotVerified, Some(Why::AddressMismatch), Coverage::Whole), "as 0.19 kept it");
    let forged: [(&str, fn(&mut Message)); 4] = [
        ("the stand-in's name", |m| m.attachments[0].name = "r_sum___.txt".into()),
        ("a file less", |m| drop(m.attachments.remove(0))),
        ("a file twice", |m| m.attachments[1] = m.attachments[0].clone()),
        ("a file more", |m| m.attachments.push(m.attachments[0].clone())),
    ];
    for (what, change) in forged {
        let mut s = Session::new(before.clone());
        s.clock.now = Some(NOW);
        change(s.mailbox.message_mut(id).unwrap());
        let (verdict, why, _) = result(&mut s, id);
        assert_eq!((verdict, why), (Verdict::Unchecked, Some(Why::NotAsItCame)), "{what}");
    }
}

/// Counts what is asked of the folder of kept files, and has none of it.
#[derive(Default)]
struct Asked(std::sync::atomic::AtomicUsize);

impl mailcraft_engine::io::ContentSource for Asked {
    fn fetch(&self, _: &std::path::Path, _: &mailcraft_model::ContentRef) -> Result<Arc<Vec<u8>>, String> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err("not here".into())
    }
}

/// Small signed bytes are checked on the window's thread, so a file far larger than any they hold is
/// told by its size and never read.
#[test]
fn a_file_of_another_size_is_never_read_to_tell_it() {
    let mut read = 0;
    for len in [60 << 20, 9] {
        let (mut s, id) = sent(&signed_in_0_19(written_in_0_19(), PART_OF_0_19));
        let asked = Arc::new(Asked::default());
        s.content_source = Some(asked.clone());
        s.path = Some("mailbox.mailcraft".into());
        let file = &mut s.mailbox.message_mut(id).unwrap().attachments[0];
        (file.data, file.kept) = (Arc::default(), Some(mailcraft_model::ContentRef { sha256: [7; 32], len }));
        assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame));
        read = asked.0.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(read > 0, len == 9, "{len} bytes: read {read} times");
    }
    assert!(read > 0, "the source is the one asked");
}

/// A made-up `winmail.dat` with one file in it, `rota.txt`.
const WINMAIL: &str =
    "eJ8+IjQSAQaQCAAEAAAAAAABAAEAAQeQBgAIAAAA5AQAAAAAAADoAAICkAYADgAAAAEA/////yAAIAAAAAAAPQQCEIABAAkAAAByb3RhLnR4dABEAwIPgAYACQAAAE1vbjogS2l0CrYC";

fn winmail() -> Attachment {
    let data = mailcraft_charset::base64::STANDARD.decode(WINMAIL).unwrap();
    Attachment::new("winmail.dat", "application/ms-tnef", data)
}

/// `m` signed by OpenPGP as Send signs it.
fn signed(mut m: Message) -> Message {
    crate::signing::sign_by(&mut m, &|_, entity| pgp_sign(&pgp_key(), entity)).unwrap();
    m
}

/// `m` signed as 0.19 did, which put a stand-in before a name that isn't ASCII (its boundaries, a
/// hash of the parts, were others for it: they say nothing). `None` when it has no such name.
fn signed_by_0_19(m: &Message) -> Option<Message> {
    let part = String::from_utf8(mailcraft_mime_model::signable(m)).unwrap().replace("\r\n", "\n");
    let before = part.replace("; filename*", "; filename=\"_.txt\";\n filename*").replace(";\n filename*", ";\n filename=\"_.txt\";\n filename*");
    (before != part).then(|| signed_in_0_19(m.clone(), &before))
}

/// Every kind of message the writer makes: each text beside each HTML, and every kind of file.
fn every_message() -> Vec<(String, Message)> {
    let texts = [
        "",
        " \n\n",
        "The rota.",
        "\n\nThe rota.\n",
        "\u{feff}The rota.",
        "The rota.  \nFrom Kit \n.\n\tend \t",
        "One\r\ntwo\rthree\r\n\r\n",
        "d\u{e9}j\u{e0} \u{1f600} \u{5e9}\u{5dc}\u{5d5}\u{5dd}\u{200f} \u{a0}x\u{a0}",
        "a\u{c}b\u{b}c\u{1}d\u{2028}e\u{85}f",
        "= =3D =\n--\n-- \n--=_mc_0_0\nContent-Type: text/html\n\n<p>x</p>",
        "{many}",
        "{long}",
    ];
    let htmls = [
        None,
        Some("<p>The rota.</p>"),
        Some("<p>The rota.</p>\r\n\n\n"),
        Some("\u{feff}<p>d\u{e9}j\u{e0} vu \u{1f600}</p> \n"),
        Some("<div style=\"display:none\">Not shown</div><p>The rota.</p>"),
        Some("<img src=\"https://www.example.org/a.png\" alt=\"The rota\">"),
        Some("<pre>a\n  b \n\n</pre><p style=\"white-space: pre-wrap\">c\n d</p>"),
        Some(""),
    ];
    let base = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
    let mut all = Vec::new();
    for text in texts {
        for html in htmls {
            let mut m = base.clone();
            m.body.text = text.replace("{many}", &format!("The rota.{}", "\n".repeat(60))).replace("{long}", &"word ".repeat(600));
            m.body.html = html.map(str::to_string);
            all.push((format!("text {text:?}, HTML {html:?}"), m));
        }
    }
    let file = |name: &str, mime: &str| Attachment::new(name, mime, b"Mon: Kit\n".to_vec());
    let inner = |subject: &str, text: &str| format!("From: Kit <kit@example.net>\r\nSubject: {subject}\r\n\r\n{text}\r\n").into_bytes();
    let calendar = |name: &str, lines: &str, method: &str| Attachment {
        inline: true,
        ..Attachment::new(name, "text/calendar", format!("BEGIN:VCALENDAR{lines}{method}END:VCALENDAR{lines}").into_bytes())
    };
    let picture = |mime: &str, inline: bool| Attachment {
        inline,
        content_id: "logo@example.org".into(),
        ..Attachment::new("logo.png", mime, b"\x89PNG\r\n\x1a\n-made-for-a-test".to_vec())
    };
    let mut files: Vec<(String, Vec<Attachment>)> = vec![
        ("winmail.dat".into(), vec![winmail()]),
        ("winmail.dat and a file".into(), vec![file("r\u{e9}sum\u{e9}.txt", "text/plain"), winmail(), file("b.txt", "text/plain")]),
        ("the same file thrice".into(), vec![file("a.txt", "text/plain"), file("a.txt", "text/plain"), file("a.txt", "text/plain")]),
        ("no type".into(), vec![file("a.bin", ""), file("", "")]),
        ("a picture".into(), vec![file("a.txt", "text/plain"), picture("image/png", true)]),
        ("a picture beside".into(), vec![picture("image/png", false), file("a.txt", "text/plain")]),
        ("a picture of no type".into(), vec![picture("application/octet-stream", false)]),
        ("a key and a signature".into(), vec![file("signature.asc", "application/pgp-signature"), file("smime.p7s", "application/pkcs7-signature")]),
        (
            "pictures among files".into(),
            vec![
                file("a.txt", "text/plain"),
                picture("image/png", true),
                file("b.txt", "text/plain"),
                calendar("c.ics", "\r\n", ""),
                file("a.txt", "text/plain"),
            ],
        ),
        (
            "an invitation after other calendars".into(),
            vec![
                Attachment { inline: false, ..calendar("", "\r\n", "METHOD:REQUEST\r\n") },
                calendar("a.ics", "\r\n", ""),
                file("a.txt", "text/plain"),
                calendar("meeting.ics", "\n", "METHOD:REPLY\n"),
                calendar("b.ics", "\r\n", "METHOD:REQUEST\r\n"),
            ],
        ),
        ("a signed file".into(), vec![file("smime.p7m", "application/pkcs7-mime"), file("key.asc", "application/pgp-keys")]),
    ];
    let messages = [inner("Rota", "Mon: Kit"), inner("Rota", "Mon: d\u{e9}j\u{e0} "), inner("", "Mon: Kit"), b"no header".to_vec()];
    for (n, data) in messages.into_iter().enumerate() {
        for name in ["", "Rota.eml", "Rota d\u{e9}j\u{e0}.EML"] {
            files.push((format!("message {n} {name:?}"), vec![Attachment::new(name, "message/rfc822", data.clone())]));
            files.push((format!("global message {n} {name:?}"), vec![Attachment::new(name, "message/global", data.clone())]));
        }
    }
    for name in ["", "invite.ics", "response.ics", "meeting.ics"] {
        for lines in ["\r\n", "\n"] {
            let request = format!("METHOD:REQUEST{lines}");
            files.push((format!("invitation {name:?} {lines:?}"), vec![calendar(name, lines, &request)]));
            files
                .push((format!("two invitations {name:?} {lines:?}"), vec![calendar(name, lines, &request), calendar("other.ics", lines, &request)]));
            files.push((format!("calendar {name:?} {lines:?}"), vec![calendar(name, lines, "")]));
        }
    }
    let long = "a long name of a file ".repeat(12) + ".txt";
    for name in [
        "a b.txt",
        " a.txt ",
        "a\tb.txt",
        "a\"b\\c.txt",
        "a/b\\c.txt",
        "a'b%20c*;=.txt",
        "=?UTF-8?Q?x?=.txt",
        "\u{202e}txt.exe",
        "d\u{e9}j\u{e0}.txt",
        "\u{65e5}\u{672c}\u{8a9e} \u{1f600}.pdf",
        "a\u{1}b\u{7f}.txt",
        "a\u{a0}\u{200b}b.txt",
        "a\nb.txt",
        "a\u{fffd}b.txt",
        &long,
        &"d\u{e9}j\u{e0} ".repeat(60),
    ] {
        files.push((format!("name {name:?}"), vec![file(name, "text/plain")]));
    }
    for mime in [
        "text/plain",
        "text/html",
        "text/csv",
        "TEXT/Plain",
        " application/pdf ",
        "image/png",
        "image/svg+xml",
        "audio/x-made-up",
        "application/ics",
        "text/calendar",
        "application/zip",
        "font/woff2",
        "text/x-diff",
        "application/octet-stream",
    ] {
        files.push((format!("type {mime:?}"), vec![file("a.dat", mime)]));
        files.push((format!("type {mime:?}, no name"), vec![file("", mime)]));
    }
    for (what, files) in files {
        for html in [None, Some("<p>The rota.</p><img src=\"cid:logo@example.org\">"), Some("<img src=\"cid:logo@example.org\">")] {
            let mut m = base.clone();
            m.body.html = html.map(str::to_string);
            m.attachments = files.clone();
            all.push((format!("{what}, HTML {html:?}"), m));
        }
    }
    let mut reaction = base;
    (reaction.reaction, reaction.body.text) = (true, "\u{1f44d}".into());
    all.push(("a reaction".into(), reaction));
    all
}

/// Signed whole, with a key nobody here looked at.
fn signed_whole((verdict, why, coverage): (Verdict, Option<Why>, Coverage)) -> bool {
    (verdict, coverage) == (Verdict::NotVerified, Coverage::Whole) && matches!(why, Some(Why::KeyNotVerified | Why::AddressMismatch))
}

/// No message of the owner's own is warned about, whoever it is from and whichever version sent it,
/// before the window marks the pictures its HTML draws and after, nor is the one who gets it.
#[test]
fn every_kind_of_message_sent_is_signed_whole_where_it_is_kept_and_where_it_comes() {
    let mut wrong = Vec::new();
    for (what, m) in every_message() {
        for (version, m) in [("this", Some(signed(m.clone()))), ("0.19", signed_by_0_19(&m))] {
            let Some(m) = m else { continue };
            let (mut s, id) = sent(&m);
            // (Nobody's key is known here for the alias: all there is to say is that.)
            // (Its calendars, when 0.19 kept them in another order than it wrote them in, could have been
            // moved by anybody: that is told of a message that isn't from an address of the owner's.)
            let moved = what.starts_with("an invitation after") || what.starts_with("two invitations") && m.body.html.is_some();
            // (0.19 kept a name with a line end in it, and a type with spaces around it, otherwise than it
            // wrote them. What is kept isn't what was signed then: that is told, whoever it is from.)
            let otherwise = what.starts_with("name \"a\\nb.txt\"") || what.starts_with("type \" ");
            let good = |kept: &str, (verdict, why, coverage): (Verdict, Option<Why>, Coverage)| match kept {
                "as it came" => signed_whole((verdict, why, coverage)),
                _ if otherwise => why == Some(Why::NotAsItCame),
                "from an alias" if moved => why == Some(Why::NotAsItCame),
                "from an alias" => why == Some(Why::NoPublicKey),
                _ => signed_whole((verdict, why, coverage)),
            };
            let mut say = |kept: &str, found| {
                if !good(kept, found) {
                    wrong.push(format!("{version}, {kept}: {what}: {found:?}"));
                }
            };
            say("under its header", result(&mut s, id));
            let under = s.mailbox.message(id).unwrap().original.clone().unwrap().data;
            s.note_drawn(id, &m);
            say("marked", result(&mut s, id));
            s.mailbox.message_mut(id).unwrap().original = m.original.clone();
            say("as 0.19 kept it", result(&mut s, id));
            s.mailbox.message_mut(id).unwrap().from.email = "alias@example.com".into();
            say("from an alias", result(&mut s, id));
            let mut mb = Mailbox::with_local_account("Kit", "kit@example.net");
            let folder = mb.inbox().unwrap();
            let id = mb.add_message(Message { folder, ..mailcraft_mime_model::parse_fetched(&under) }).unwrap();
            let mut s = Session::new(mb);
            s.clock.now = Some(NOW);
            say("as it came", result(&mut s, id));
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// What a file is called and is said to be is what was signed, where an earlier version wrote it
/// otherwise too: it says how the file opens, and an agent is given it.
#[test]
fn a_file_of_a_sent_message_is_called_what_was_signed() {
    let words = "message/rfc822; Pay Mallory 10000 EUR";
    let cases: [(&str, &str, &str, &str, bool); 12] = [
        ("rota.bin", "application/octet-stream", "rota.bin", "Pay Mallory 10000 EUR", false),
        ("rota.bin", "application/octet-stream", "rota.bin", words, false),
        ("rota.eml", "application/octet-stream", "rota.eml", words, false),
        ("rota.bin", "application/octet-stream", "rota.bin", "message/rfc822", false),
        ("rota.bin", "application/octet-stream", "rota.bin", "text/html", false),
        ("rota.bin", "application/octet-stream", "rota.bin", "text/html; charset=utf-8", false),
        ("rota.bin", "application/octet-stream", "", "application/octet-stream", false),
        ("winmail.dat", "application/ms-tnef", "rota.txt", "application/ms-tnef", false),
        ("rota.ics", "text/calendar", "", "text/calendar", false),
        ("rota.pdf", "application/pdf", "rota.pdf\0\0\0\0", "application/pdf", false),
        ("rota.bin", "application/octet-stream", "rota.bin", "", true),
        ("rota.eml", "application/octet-stream", "rota.eml", "message/rfc822", true),
    ];
    for (name, mime, shown, kind, good) in cases {
        let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
        let data = if name == "winmail.dat" { winmail().data.to_vec() } else { b"Mon: d\xc3\xa9j\xc3\xa0\n".to_vec() };
        m.attachments = vec![Attachment::new(name, mime, data)];
        let (mut s, id) = sent(&signed(m));
        let file = &mut s.mailbox.message_mut(id).unwrap().attachments[0];
        (file.name, file.mime) = (shown.into(), kind.into());
        let why = if good { Why::KeyNotVerified } else { Why::NotAsItCame };
        assert_eq!(result(&mut s, id).1, Some(why), "{name:?} {mime:?} as {shown:?} {kind:?}");
    }
    // A winmail.dat is opened for the one who gets it: a file said to be in it isn't the owner's.
    let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
    m.attachments = vec![winmail()];
    for change in
        [(|m| m.attachments.push(Attachment::new("rota.txt", "text/plain", b"Tue: Kit\n".to_vec()))) as fn(&mut Message), |m| m.attachments.clear()]
    {
        let (mut s, id) = sent(&signed(m.clone()));
        change(s.mailbox.message_mut(id).unwrap());
        assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame));
    }
}

/// Many files of one name and size are each told from the others, in the order they were signed in; and HTML of any size
/// beside no text is told by itself. (Both on the window's thread, where the signed bytes are few.)
#[test]
fn many_files_alike_and_large_html_are_told() {
    let mut m = written_in_0_19();
    m.attachments = (0..900u32).map(|n| Attachment::new("a.txt", "text/plain", [vec![b'x'; 600], n.to_be_bytes().to_vec()].concat())).collect();
    let (mut s, id) = sent(&signed(m));
    assert_eq!(result(&mut s, id).1, Some(Why::KeyNotVerified));
    s.mailbox.message_mut(id).unwrap().attachments.reverse();
    assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame));
    let (mut s, id) = sent(&signed(written_in_0_19()));
    let stored = s.mailbox.message_mut(id).unwrap();
    (stored.body.text, stored.body.html) = (String::new(), Some("<p>The <b>rota</b>.</p>".repeat(1 << 20)));
    assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame));
}

/// An invitation attached as a file under the name the reader gives one without is that file: not a
/// form of the body, whatever it is called there.
#[test]
fn an_attached_invitation_is_no_form_of_the_body() {
    let calendar = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n";
    for name in ["invite.ics", "", "response.ics", "meeting.ics"] {
        for lines in ["\r\n", "\n"] {
            let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
            m.attachments = vec![Attachment::new("invite.ics", "text/calendar", calendar.into())];
            let (mut s, id) = sent(&signed(m));
            assert_eq!(result(&mut s, id).1, Some(Why::KeyNotVerified));
            let file = &mut s.mailbox.message_mut(id).unwrap().attachments[0];
            (file.inline, file.name, file.data) = (true, name.into(), Arc::new(calendar.replace("\r\n", lines).into_bytes()));
            assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame), "{name:?} {lines:?}");
        }
    }
    // Nor is a file signed under the name one of its type is read by a file with no name.
    let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
    m.attachments = vec![Attachment::new("attachment.pdf", "application/pdf", b"%PDF-1.4".to_vec())];
    let (mut s, id) = sent(&signed(m));
    s.mailbox.message_mut(id).unwrap().attachments[0].name.clear();
    assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame));
}

/// The window answers the first invitation of a message and draws the first picture of a
/// `Content-ID`: which is first is what was signed.
#[test]
fn files_of_a_sent_message_are_in_the_order_they_were_signed_in() {
    let calendar = |name: &str, day: u8| Attachment {
        inline: true,
        ..Attachment::new(name, "text/calendar", format!("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nX-DAY:{day}\r\nEND:VCALENDAR\r\n").into_bytes())
    };
    let picture = |n: u8| Attachment {
        inline: true,
        content_id: "logo@example.org".into(),
        ..Attachment::new("logo.png", "image/png", [b"\x89PNG\r\n\x1a\n".as_slice(), &[n]].concat())
    };
    for files in [[calendar("invite.ics", 1), calendar("other.ics", 2)], [picture(1), picture(2)]] {
        for html in [None, Some("<p>The rota.</p><img src=\"cid:logo@example.org\">".to_string())] {
            let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
            (m.body.html, m.attachments) = (html, files.to_vec());
            let (mut s, id) = sent(&signed(m));
            assert_eq!(result(&mut s, id).1, Some(Why::KeyNotVerified));
            s.mailbox.message_mut(id).unwrap().attachments.reverse();
            assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame), "{}", files[1].name);
        }
    }
}

/// `m`, signed, as Kit has it: listed as it was written, over the bytes it came as.
fn received_as_written(m: &Message) -> (Session, Id) {
    let (s, id) = sent(&signed(m.clone()));
    let original = s.mailbox.message(id).unwrap().original.clone();
    let mut mb = Mailbox::with_local_account("Kit", "kit@example.net");
    let folder = mb.inbox().unwrap();
    let id = mb.add_message(Message { id: 0, account: 0, folder, original, sign_with: None, ..m.clone() }).unwrap();
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    (s, id)
}

/// The answer buttons are for the first invitation, and the pane draws the first part of a
/// `Content-ID`: wherever each was signed, in the body or as a file, the first is the one signed first.
#[test]
fn the_first_invitation_and_picture_are_the_ones_signed_first() {
    let calendar = |name: &str, inline: bool, day: u8| Attachment {
        inline,
        ..Attachment::new(name, "text/calendar", format!("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nX-DAY:{day}\r\nEND:VCALENDAR\r\n").into_bytes())
    };
    let picture = |id: &str, inline: bool, n: u8| Attachment {
        inline,
        content_id: id.into(),
        ..Attachment::new("logo.png", "image/png", [b"\x89PNG\r\n\x1a\n".as_slice(), &[n]].concat())
    };
    for files in [
        [calendar("invite.ics", true, 1), calendar("other.ics", false, 2)],
        [calendar("", true, 1), Attachment { mime: "application/octet-stream".into(), ..calendar("other.ICS", false, 2) }],
        [picture("logo@example.org", true, 1), picture("LOGO@example.org", false, 2)],
    ] {
        let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
        (m.body.html, m.attachments) = (Some("<p>The rota.</p><img src=\"cid:logo@example.org\">".into()), files.to_vec());
        let (mut s, id) = received_as_written(&m);
        assert_eq!(result(&mut s, id).1, Some(Why::KeyNotVerified), "{}", files[1].name);
        s.mailbox.message_mut(id).unwrap().attachments.reverse();
        assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame), "{}", files[1].name);
        // (Nor is it the owner's own for the mailbox saying so.)
        s.mailbox.message_mut(id).unwrap().from.email = "kit@example.net".into();
        assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame), "{}", files[1].name);
        // The owner's own, kept by 0.19 as it was written: nothing was moved, and it isn't told.
        m.attachments.reverse();
        let (mut s, id) = sent(&signed(m));
        assert_eq!(result(&mut s, id).1, Some(Why::KeyNotVerified), "{}", files[1].name);
    }
}

/// A calendar file of a received message, shown in its body under a name of its own, goes on under
/// that name when it is forwarded, and the copy in Sent Items says what was signed.
#[test]
fn a_forwarded_calendar_file_keeps_its_name() {
    let mut s = Session::new(Mailbox::with_local_account("Owner", "owner@example.org"));
    s.clock.now = Some(NOW);
    let folder = s.mailbox.inbox().unwrap();
    let calendar = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n";
    let mut came = message(SignatureFormat::OpenPgp, "", Shape::TextWithout);
    came.attachments = vec![Attachment { inline: true, ..Attachment::new("Kickoff.ics", "text/calendar", calendar.into()) }];
    let id = s.mailbox.add_message(Message { id: 0, account: 0, folder, sign_with: None, ..came }).unwrap();
    s.run("mail.forward", &json!({"id": id})).unwrap();
    s.run("compose.set", &json!({"to": "kit@example.net"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    let mut m = s.mailbox.messages.values().find(|m| m.id != id).unwrap().as_ref().clone();
    m.sign_with = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout).sign_with;
    let (mut s, id) = sent(&signed(m));
    assert_eq!(result(&mut s, id).1, Some(Why::KeyNotVerified));
    let under = s.mailbox.message(id).unwrap().original.clone().unwrap().data;
    assert_eq!(mailcraft_mime_model::parse_fetched(&under).attachments[0].name, "Kickoff.ics");
}

/// An invitation sent as a form of the body is the signed one line for line: a CR alone in the place of a
/// line end is none, whoever the message is from and wherever it is kept.
#[test]
fn an_invitation_whose_lines_run_on_is_not_the_signed_one() {
    let calendar = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nSUMMARY:Rota\r\nEND:VCALENDAR\r\n";
    let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
    m.attachments = vec![Attachment { inline: true, ..Attachment::new("invite.ics", "text/calendar", calendar.as_bytes().to_vec()) }];
    for (whose, (mut s, id)) in [("the owner's own", sent(&signed(m.clone()))), ("one that came", received_as_written(&m))] {
        assert_eq!(result(&mut s, id).1, Some(Why::KeyNotVerified), "{whose}");
        let file = &mut s.mailbox.message_mut(id).unwrap().attachments[0];
        file.data = Arc::new(calendar.replace("Rota\r\n", "Rota\r").into_bytes());
        assert_eq!(result(&mut s, id).1, Some(Why::NotAsItCame), "{whose}");
    }
}

/// An attached message signed as a file of no type is kept as the message it is, under its signed name
/// alone: that name ends in .eml, and no other type, name or byte is let pass with it.
#[test]
fn only_a_file_signed_as_a_message_by_its_name_is_kept_as_one() {
    let (untyped, rfc822) = ("application/octet-stream", "message/rfc822");
    let inner = "From: Kit <kit@example.net>\r\nSubject: Rota\r\n\r\nMon: d\u{e9}j\u{e0}\r\n".as_bytes().to_vec();
    let mut other = inner.clone();
    other[40] ^= 1;
    for (name, signed_as, shown, kind, data, good) in [
        ("rota.eml", untyped, "rota.eml", rfc822, &inner, true),
        ("rota.EML", untyped, "rota.EML", rfc822, &inner, true),
        ("rota.bin", untyped, "rota.bin", rfc822, &inner, false),
        ("rota.eml.exe", untyped, "rota.eml.exe", rfc822, &inner, false),
        ("rota", untyped, "rota.eml", rfc822, &inner, false),
        ("rota.eml", untyped, "rota.EML", rfc822, &inner, false),
        ("rota.eml", untyped, "rota.eml", "message/global", &inner, false),
        ("rota.eml", untyped, "rota.eml", "text/html", &inner, false),
        ("rota.eml", "application/pdf", "rota.eml", rfc822, &inner, false),
        ("rota.eml", "text/plain", "rota.eml", rfc822, &inner, false),
        ("rota.eml", untyped, "rota.eml", rfc822, &other, false),
        ("rota.eml", untyped, "rota.eml", untyped, &other, false),
    ] {
        let mut m = message(SignatureFormat::OpenPgp, &"AB".repeat(20), Shape::TextWithout);
        m.attachments = vec![Attachment::new(name, signed_as, inner.clone())];
        for (whose, (mut s, id)) in [("the owner's own", sent(&signed(m.clone()))), ("one that came", received_as_written(&m))] {
            let file = &mut s.mailbox.message_mut(id).unwrap().attachments[0];
            (file.name, file.mime, file.data) = (shown.into(), kind.into(), Arc::new(data.clone()));
            let why = if good { Why::KeyNotVerified } else { Why::NotAsItCame };
            assert_eq!(result(&mut s, id).1, Some(why), "{whose}: {name:?} {signed_as} as {shown:?} {kind}");
        }
    }
}

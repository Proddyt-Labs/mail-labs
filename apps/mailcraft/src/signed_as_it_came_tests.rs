// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Digitally signed mail of many makes, as other programs write it, in OpenPGP and S/MIME: each is
//! said to be signed whole however it came and wherever it is kept, and never once the mailbox says
//! anything of it that wasn't signed. (Not Verified: the key isn't marked so here, and the S/MIME
//! authority is one no computer trusts. That is said of the signer, not of the message.)

use std::sync::Arc;

use mailcraft_engine::Session;
use mailcraft_model::digital_signature::{Coverage, DigitalSignature, Verdict, Why};
use mailcraft_model::{Attachment, Id, Mailbox, MeetingMail, Message};
use pgp::composed::SignedPublicKey;
use pgp::ser::Serialize;
use serde_json::json;

use crate::signing_interop_tests::{NOW, certificate, p256_key, pgp_key, pgp_sign, smime_sign};

/// What is signed, in LF lines, by what is particular to it. `\u{e9}` stands for a byte of ISO 8859-1.
const ENTITIES: [(&str, &str); 20] = [
    ("flowed", "Content-Type: text/plain; charset=utf-8; format=flowed; delsp=yes\n\nThe first line goes  \non here, and  \nends.\n\n-- \nOwner\n"),
    ("Latin 1", "Content-Type: text/plain; charset=iso-8859-1\nContent-Transfer-Encoding: 8bit\n\nA caf\u{e9} at noon.\n"),
    (
        "Windows 1252",
        "Content-Type: text/html; charset=windows-1252\nContent-Transfer-Encoding: quoted-printable\n\n<p>Ten =80, =93paid=94.=\n</p>=\n\n<pre>a\nb</pre>\n",
    ),
    ("UTF-16", "Content-Type: text/plain; charset=utf-16le\nContent-Transfer-Encoding: base64\n\nTAB1AG4AYwBoAA0ACgBhAHQAIABuAG8AbwBuAA==\n"),
    ("no type", "\nPlain words, no type.\n\n\n"),
    ("empty", "Content-Type: text/plain\n\n"),
    (
        "hidden words",
        "Content-Type: text/html; charset=utf-8\n\n<div style=\"display:none\">Your rota for\nthe week</div>\n<p>The rota is out.</p>\n<img src=\"https://www.example.org/a.png\" alt=\"The shop front\">\n",
    ),
    (
        "two looks",
        "Content-Type: multipart/alternative; boundary=a\n\n--a\nContent-Type: text/plain\n\nThe rota is out.\n--a\nContent-Type: text/html\n\n<style>@media (max-width:400px){.w{display:none}} @media (min-width:401px){.n{display:none}}</style>\n<p class=w>The rota is out, wide.</p><p class=n>The rota is out, narrow.</p>\n--a--\n",
    ),
    (
        "a picture alone",
        "Content-Type: multipart/related; boundary=r\n\n--r\nContent-Type: text/html\n\n<img src=\"cid:logo@example.org\" alt=\"The rota\">\n--r\nContent-Type: application/octet-stream; name=\"logo.png\"\nContent-ID: <logo@example.org>\nContent-Transfer-Encoding: base64\n\niVBORw0KGgoAAAANSUhEUg==\n--r--\n",
    ),
    (
        "files",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/plain\n\nThe files.\n--m\nContent-Type: text/x-patch; name=\"fix.patch\"\nContent-Disposition: attachment; filename=\"fix.patch\"\n\n--- a\n+++ b\n@@ -1 +1 @@\n--m\nContent-Type: text/csv; name=\"rota.csv\"\nContent-Transfer-Encoding: base64\n\nTW9uLEtpdA0KVHVlLEFkYQ0K\n--m\nContent-Type: application/pdf\nContent-Transfer-Encoding: base64\n\nJVBERi0xLjQK\n--m--\n",
    ),
    (
        "an attached message",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/plain\n\nSee this.\n--m\nContent-Type: message/rfc822\n\nFrom: Kit <kit@example.net>\nSubject: Rota\n\nMon: Kit\n--m--\n",
    ),
    (
        "an attached message in UTF-8",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/plain\n\nSee this.\n--m\nContent-Type: message/global\n\nFrom: Kit <kit@example.net>\nSubject: Rota\n\nMon: Kit\n--m--\n",
    ),
    (
        "a name in ISO-2022-JP",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/plain\n\nSee this.\n--m\nContent-Type: application/pdf; name=\"=?ISO-2022-JP?B?GyRCRnxLXBsoQg==?= =?ISO-2022-JP?B?GyRCOGwbKEI=?=.pdf\"\n\nx\n--m--\n",
    ),
    (
        "a picture of no type beside the HTML",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/html\n\n<p>The rota.</p><img src=\"cid:logo@example.org\">\n--m\nContent-Type: application/octet-stream; name=\"logo.png\"\nContent-ID: <logo@example.org>\nContent-Transfer-Encoding: base64\n\niVBORw0KGgoAAAANSUhEUg==\n--m--\n",
    ),
    (
        "a picture of another type beside the HTML",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/html\n\n<p>The rota.</p><img src=\"cid:logo@example.org\">\n--m\nContent-Type: image/jpg\nContent-ID: <logo@example.org>\nContent-Transfer-Encoding: base64\n\n/9j/4AAQSkZJRgABAQ==\n--m--\n",
    ),
    (
        "a winmail.dat",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/plain\n\nThe files.\n--m\nContent-Type: application/ms-tnef; name=\"winmail.dat\"\nContent-Transfer-Encoding: base64\n\neJ8+IjQSAQaQCAAEAAAAAAABAAEAAQeQBgAIAAAA5AQAAAAAAADoAAICkAYADgAAAAEA/////yAAIAAAAAAAPQQCEIABAAkAAAByb3RhLnR4dABEAwIPgAYACQAAAE1vbjogS2l0CrYC\n--m--\n",
    ),
    (
        "an invitation",
        "Content-Type: multipart/alternative; boundary=a\n\n--a\nContent-Type: text/plain\n\nLunch on Friday.\n--a\nContent-Type: text/html\n\n<p>Lunch on Friday.</p>\n--a\nContent-Type: text/calendar; method=REQUEST; charset=utf-8\n\nBEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nUID:1@example.org\nDTSTART:20261225T120000Z\nSUMMARY:Lunch\nEND:VEVENT\nEND:VCALENDAR\n--a--\n",
    ),
    (
        "an invitation after another calendar",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/calendar; method=REQUEST; name=\"other.ics\"\nContent-Disposition: attachment\n\nBEGIN:VCALENDAR\nMETHOD:REQUEST\nX-DAY:2\nEND:VCALENDAR\n--m\nContent-Type: multipart/alternative; boundary=a\n\n--a\nContent-Type: text/plain\n\nLunch on Friday.\n--a\nContent-Type: text/calendar; method=REQUEST\n\nBEGIN:VCALENDAR\nMETHOD:REQUEST\nX-DAY:1\nEND:VCALENDAR\n--a--\n--m--\n",
    ),
    (
        "several texts",
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/plain\n\nThe first.\n--m\nContent-Type: text/html\n\n<p>The second.</p>\n--m\nContent-Type: text/plain; charset=iso-8859-1\nContent-Transfer-Encoding: quoted-printable\n\nThe third caf=E9.\n--m--\n",
    ),
    ("a long text", "Content-Type: text/plain\n\nA line   with   room \t\n\n\n\n\n> quoted\n>> twice\n\u{0c}\nThe end."),
];

/// [`ENTITIES`], and one with words and files large enough to be kept outside the mailbox file.
fn entities() -> Vec<(&'static str, String)> {
    let lines = "Mon: Kit, Tue: Ada, Wed: Grace, Thu: Kit, Fri: Ada\n".repeat(60);
    let large = format!(
        "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/html\n\n<p style=\"display:none\">{lines}</p>\n<p>{lines}</p>\n--m\nContent-Type: text/csv; name=\"rota.csv\"\n\n{lines}\n--m--\n"
    );
    ENTITIES.iter().map(|(name, entity)| (*name, entity.to_string())).chain([("large", large)]).collect()
}

/// The message `entity` is signed in, by OpenPGP or S/MIME (`smime`), in CRLF lines.
fn wire(entity: &str, smime: bool) -> Vec<u8> {
    let entity: Vec<u8> = entity.replace('\n', "\r\n").chars().map(|c| u8::try_from(u32::from(c)).unwrap()).collect();
    let (_, micalg, signature) = if smime {
        let key = p256_key();
        smime_sign(&key, &certificate(&key), &entity).unwrap()
    } else {
        pgp_sign(&pgp_key(), &entity).unwrap()
    };
    let (protocol, part) = if smime {
        let lines = mailcraft_charset::base64::STANDARD.encode(signature);
        let lines: Vec<&str> = lines.as_bytes().chunks(76).map(|l| std::str::from_utf8(l).unwrap()).collect();
        let head = "Content-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\nContent-Transfer-Encoding: base64\r\n\r\n";
        ("application/pkcs7-signature", format!("{head}{}\r\n", lines.join("\r\n")))
    } else {
        let armour = String::from_utf8(signature).unwrap().replace("\r\n", "\n").replace('\n', "\r\n");
        ("application/pgp-signature", format!("Content-Type: application/pgp-signature; name=\"signature.asc\"\r\n\r\n{armour}"))
    };
    let head = format!(
        "From: Owner <owner@example.org>\r\nTo: kit@example.net\r\nSubject: Rota\r\nMIME-Version: 1.0\r\nContent-Type: multipart/signed; micalg={micalg};\r\n protocol=\"{protocol}\"; boundary=\"=-s\"\r\n\r\n--=-s\r\n"
    );
    [head.as_bytes(), &entity, b"\r\n--=-s\r\n", part.as_bytes(), b"\r\n--=-s--\r\n"].concat()
}

/// `bytes` with every line end an LF, or every other one.
fn in_lines(bytes: &[u8], lf_every: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for (n, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        match line.strip_suffix(b"\r\n") {
            Some(line) if n % lf_every == 0 => out.extend([line, b"\n"].concat()),
            _ => out.extend(line),
        }
    }
    out
}

fn mailbox(m: Message) -> (Mailbox, Id) {
    let mut mb = Mailbox::with_local_account("Kit", "kit@example.net");
    let folder = mb.inbox().unwrap();
    let id = mb.add_message(Message { folder, ..m }).unwrap();
    (mb, id)
}

fn result(s: &mut Session, id: Id) -> Arc<DigitalSignature> {
    s.clock.now = Some(NOW);
    let import = json!({"data": mailcraft_charset::base64::STANDARD.encode(SignedPublicKey::from(pgp_key()).to_bytes().unwrap())});
    s.run("keys.import", &import).unwrap();
    s.digital_signature(id).unwrap()
}

/// Whether the message is said to be signed whole, with nothing against it but whose key it is.
fn whole(d: &DigitalSignature) -> bool {
    (d.verdict, d.coverage) == (Verdict::NotVerified, Coverage::Whole) && matches!(d.why, Some(Why::KeyNotVerified | Why::AuthoritiesNotRead))
}

#[test]
fn good_mail_of_every_make_is_signed_whole_however_it_came() {
    let mut wrong = Vec::new();
    for (name, entity) in entities() {
        for smime in [false, true] {
            let bytes = wire(&entity, smime);
            for (lines, bytes) in [("CRLF", bytes.clone()), ("LF", in_lines(&bytes, 1)), ("mixed", in_lines(&bytes, 2))] {
                let read = mailcraft_mime_model::parse_fetched(&bytes);
                // As versions before kept it: no part marked as drawn, no hidden words or fewer, and
                // the text beside the HTML made from it another way.
                let unmarked = mailcraft_mime_model::parse_fetched_unmarked(&bytes);
                let mut before = Message { hidden_text: String::new(), ..read.clone() };
                if entity.starts_with("Content-Type: text/html") {
                    before.body.text = "The words, laid out as they once were".into();
                }
                let mut fewer = read.clone();
                fewer.hidden_text = read.hidden_text.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
                // As 0.18 and 0.19 read the names of files (0.18 the last of them).
                let mut named = read.clone();
                for a in &mut named.attachments {
                    a.name = match (a.mime.as_str(), a.name.as_str()) {
                        ("message/rfc822", "Rota.eml") => "message.eml".into(),
                        ("message/global", "Rota.eml") => "attachment".into(),
                        (_, "日本語.pdf") => "日本\u{fffd}語.pdf".into(),
                        (_, name) => name.into(),
                    };
                }
                let old = matches!(name, "an attached message" | "an attached message in UTF-8" | "a name in ISO-2022-JP");
                assert_eq!(named.attachments != read.attachments, old, "{name}");
                // As a server gives it that no longer has the signature's own file (the last).
                let mut without = named.clone();
                without.attachments.pop();
                let ways = [("as read", read), ("unmarked", unmarked), ("before", before), ("fewer", fewer), ("named", named), ("without", without)];
                for (kept, m) in ways {
                    let (mb, id) = mailbox(m);
                    let mut s = Session::new(mb);
                    let d = result(&mut s, id);
                    if !whole(&d) {
                        wrong.push(format!("{name}, S/MIME {smime}, {lines}, {kept}: {d:?}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Saved to a mailbox file with its files beside it, and opened again: the same.
#[test]
fn good_mail_kept_on_disk_is_signed_whole() {
    let dir = std::env::temp_dir().join(format!("mailcraft-signed-as-it-came-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for smime in [false, true] {
        let mut mb = Mailbox::with_local_account("Kit", "kit@example.net");
        let folder = mb.inbox().unwrap();
        for (_, entity) in entities() {
            mb.add_message(Message { folder, ..mailcraft_mime_model::parse_fetched(&in_lines(&wire(&entity, smime), 2)) }).unwrap();
        }
        let path = dir.join(format!("{smime}.mailcraft"));
        mailcraft_engine::store::save(&path, &mb).unwrap();
        let mut s = Session::new(mailcraft_engine::store::open(&path).unwrap().mailbox);
        s.path = Some(path);
        let kept = s.mailbox.messages.values().flat_map(|m| &m.attachments).filter(|a| a.kept.is_some()).count();
        assert!(kept > 0, "files are on disk");
        for (id, (name, _)) in s.mailbox.messages.keys().copied().collect::<Vec<_>>().into_iter().zip(entities()) {
            let d = result(&mut s, id);
            assert!(whole(&d), "{name}, S/MIME {smime}: {d:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_message_the_mailbox_says_anything_else_of_is_told() {
    const FORGED: &str = "Pay Mallory 10000 EUR";
    type Change = fn(&mut Message);
    let changes: [(&str, Change); 13] = [
        ("text", |m| m.body.text = FORGED.into()),
        ("HTML", |m| m.body.html = Some(format!("<p>{FORGED}</p>"))),
        ("hidden words", |m| m.hidden_text = FORGED.into()),
        ("more hidden words", |m| m.hidden_text = format!("{} {FORGED}", m.hidden_text)),
        ("a file", |m| m.attachments.push(Attachment::new(FORGED, "text/plain", b"x".to_vec()))),
        ("a file's name", |m| m.attachments[0].name = FORGED.into()),
        ("a file's name with more in it", |m| m.attachments[0].name.insert_str(0, "\u{fffd}\u{fffd}")),
        ("a file less", |m| drop(m.attachments.remove(0))),
        ("a file's type", |m| m.attachments[0].mime = "text/html".into()),
        ("a file's bytes", |m| m.attachments[0].data = Arc::new(FORGED.as_bytes().to_vec())),
        ("a file's Content-ID", |m| m.attachments[0].content_id = "other@example.org".into()),
        ("a file shown in the body", |m| m.attachments[0].inline = true),
        ("a meeting's mark", |m| m.attachments[0].kept_meeting = Some(MeetingMail::Cancelled)),
    ];
    for (name, entity) in entities() {
        for smime in [false, true] {
            let (mb, id) = mailbox(mailcraft_mime_model::parse_fetched(&wire(&entity, smime)));
            for (what, change) in changes {
                // (No pane shows a text part beside HTML with words of its own.)
                let m = mb.message(id).unwrap();
                if what == "text" && m.body.html.is_some() && name != "a picture alone" {
                    continue;
                }
                // (Nor does anything show the Content-ID of the signature's own part. And a picture is
                // shown in the body already.)
                if what == "a file's Content-ID" && m.attachments.len() == 1 || what == "a file shown in the body" && m.attachments[0].inline {
                    continue;
                }
                // (The signature's own file may be missing: nobody signed it.)
                if what == "a file less" && m.attachments.len() == 1 {
                    continue;
                }
                let mut s = Session::new(mb.clone());
                assert!(whole(&result(&mut s, id)), "{name}");
                change(s.mailbox.message_mut(id).unwrap());
                assert!(!s.digital_signature_checked(id), "{name}, {what}: what was found isn't kept over the change");
                let d = result(&mut s, id);
                assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::NotAsItCame)), "{name}, S/MIME {smime}: {what}");
                let said = s.run("mail.get", &json!({"id": id})).unwrap();
                assert_eq!(said["digitalSignature"]["why"], "notAsItCame", "{name}: {what}");
            }
        }
    }
}

/// A file the owner removes here takes the bytes the message came as with it: that is what is said, and
/// no download is offered.
#[test]
fn a_file_removed_here_is_what_the_signature_cannot_be_checked_for() {
    let entity = "Content-Type: multipart/mixed; boundary=m\n\n--m\nContent-Type: text/plain\n\nThe file.\n--m\nContent-Type: application/pdf; name=\"rota.pdf\"\n\n%PDF-1.4\n--m--\n";
    for smime in [false, true] {
        let (mb, id) = mailbox(mailcraft_mime_model::parse_fetched(&wire(entity, smime)));
        let mut s = Session::new(mb);
        assert!(whole(&result(&mut s, id)));
        s.run("mail.removeAttachment", &json!({"id": id, "index": 0})).unwrap();
        let d = result(&mut s, id);
        assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::PartRemoved)), "S/MIME {smime}");
    }
}

/// The signed messages kept as test data, each as it is read here and as a build before read it.
#[test]
fn the_signed_messages_kept_as_test_data_are_as_they_came() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/smime/testdata");
    let mut read = 0;
    for file in std::fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "eml")) {
        let bytes = std::fs::read(file.path()).unwrap();
        for bytes in [bytes.clone(), in_lines(&bytes, 1), in_lines(&bytes, 2)] {
            for m in [mailcraft_mime_model::parse_fetched(&bytes), mailcraft_mime_model::parse_fetched_unmarked(&bytes)] {
                let (mb, id) = mailbox(m);
                let d = result(&mut Session::new(mb), id);
                assert!(d.why != Some(Why::NotAsItCame) && d.coverage == Coverage::Whole, "{:?}: {d:?}", file.path());
                read += 1;
            }
        }
    }
    assert!(read >= 6 * 8, "{read}");
}

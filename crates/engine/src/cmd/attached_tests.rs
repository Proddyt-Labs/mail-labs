// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The files inside an attached message (#3026): marked by `mail.get` and listed by it with
//! `index`, saved and opened by `inner`, saved all at once by `index`, and refused for anything
//! else.
//!
//! The people, hosts and files are invented.

use mailcraft_model::{Address, Attachment, Id, Mailbox, Message};
use serde_json::{Value, json};

use crate::{CmdError, Session};

/// The bytes of a PDF of Bo's plans (not a real one: only its start is a PDF's).
pub(crate) fn plans_pdf() -> Vec<u8> {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    pdf.extend((0..3_000u32).map(|i| (i % 251) as u8));
    pdf
}

/// A message from Bo, as it is forwarded as an attachment: its text, then `plans.pdf`, a program
/// and a file whose name tries to leave the folder it is saved in.
pub(crate) fn forwarded(pdf: &[u8]) -> Vec<u8> {
    let encoded = mailcraft_charset::base64::STANDARD.encode(pdf);
    let lines: Vec<&str> = encoded.as_bytes().chunks(76).filter_map(|c| std::str::from_utf8(c).ok()).collect();
    format!(
        "From: Bo Brandt <bo@example.org>\r\n\
         To: Ada <ada@example.org>\r\n\
         Subject: The plans\r\n\
         Date: Tue, 3 Nov 2026 10:00:00 +0000\r\n\
         Message-ID: <plans@example.org>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"inner\"\r\n\
         \r\n\
         --inner\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         The plans are attached.\r\n\
         --inner\r\n\
         Content-Type: application/pdf; name=\"plans.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"plans.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\r\n\
         --inner\r\n\
         Content-Type: application/x-msdownload; name=\"setup.exe\"\r\n\
         Content-Disposition: attachment; filename=\"setup.exe\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         TVqQAAMAAAAEAAAA\r\n\
         --inner\r\n\
         Content-Type: text/plain; name=\"notes.txt\"\r\n\
         Content-Disposition: attachment; filename=\"../../notes.txt\"\r\n\
         \r\n\
         Bring the drawings.\r\n\
         --inner--\r\n",
        lines.join("\r\n")
    )
    .into_bytes()
}

/// Ada's mailbox with one message in its Inbox: Bo's message attached (0) and a cover PDF (1).
fn session() -> (Session, Id) {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.inbox().unwrap();
    let m = Message {
        folder: inbox,
        subject: "Fw: The plans".into(),
        from: Address::new("Cy Cole", "cy@example.net"),
        to: vec![Address::new("Ada", "ada@example.org")],
        date: 1_790_000_000,
        attachments: vec![
            Attachment::new("The plans.eml", "Message/RFC822; charset=utf-8", forwarded(&plans_pdf())),
            Attachment::new("cover.pdf", "application/pdf", b"%PDF-1.4 cover".to_vec()),
        ],
        ..Default::default()
    };
    let id = mb.add_message(m).unwrap();
    (Session::new(mb), id)
}

fn data(v: &Value) -> Vec<u8> {
    crate::cmd::base64_decode(v["data"].as_str().unwrap()).unwrap()
}

/// A folder of its own under the system's temporary one, removed when the test is over.
struct Temp(std::path::PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("mailcraft-attached-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The files inside a list of their own: `mail.get` only marks an attached message, and lists
/// what is inside it when asked by `index` (benandez on #3078).
fn listed(s: &mut Session, id: Id, index: Value) -> Value {
    s.run("mail.get", &json!({"id": id, "index": index})).unwrap()
}

#[test]
fn mail_get_marks_an_attached_message_and_lists_its_files_by_index() {
    let (mut s, id) = session();
    let got = s.run("mail.get", &json!({"id": id})).unwrap();
    assert_eq!(got["attachments"][0]["attachedMessage"], true, "{got}");
    assert!(got["attachments"][0].get("attachments").is_none(), "nothing inside it is read: {got}");
    // A file of any other kind is not marked.
    assert!(got["attachments"][1].get("attachedMessage").is_none() && got["attachments"][1].get("attachments").is_none());
    let got = listed(&mut s, id, json!(0));
    assert_eq!((&got["id"], &got["index"]), (&json!(id), &json!(0)), "{got}");
    let inner = &got["attachments"];
    let names: Vec<&str> = inner.as_array().unwrap().iter().filter_map(|f| f["name"].as_str()).collect();
    assert_eq!(names, ["plans.pdf", "setup.exe", "../../notes.txt"]);
    assert_eq!(inner[0], json!({"inner": 0, "name": "plans.pdf", "mime": "application/pdf", "size": plans_pdf().len(), "inline": false}));
    // `index` read as every command reads a whole number, `0.0` too.
    assert_eq!(listed(&mut s, id, json!(0.0)), got);
    assert_eq!(s.attached_files(id, 0).unwrap().iter().map(|f| f.inner).collect::<Vec<_>>(), [0, 1, 2]);
    // The PDF has nothing inside it, and there is no attachment 2.
    let e = s.run("mail.get", &json!({"id": id, "index": 1})).unwrap_err();
    assert!(e.to_string().contains("isn't an attached message"), "{e}");
    assert!(s.run("mail.get", &json!({"id": id, "index": 2})).is_err());
    // An `index` that isn't a whole number is refused, never taken for the message itself.
    for junk in [json!(null), json!("0"), json!(-1), json!(0.5), json!([0]), json!(true)] {
        let e = s.run("mail.get", &json!({"id": id, "index": junk})).unwrap_err();
        assert!(matches!(e, CmdError::Params(_)), "{junk}: {e}");
    }
}

/// A message to attach (`message/rfc822`) of `parts` text files.
fn of_parts(n: usize, parts: usize) -> Vec<u8> {
    let mut raw = format!(
        "From: Bo Brandt <bo@example.org>\r\n\
         Subject: Batch {n}\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b{n}\"\r\n\
         \r\n"
    )
    .into_bytes();
    for i in 0..parts {
        raw.extend_from_slice(
            format!("--b{n}\r\nContent-Type: text/plain; name=\"part-{i}.txt\"\r\nContent-Disposition: attachment; filename=\"part-{i}.txt\"\r\n\r\nPart {i}.\r\n").as_bytes(),
        );
    }
    raw.extend_from_slice(format!("--b{n}--\r\n").as_bytes());
    raw
}

/// benandez on #3078: a message with several attached messages, each of many parts, and one
/// larger than an attached message is read at. `mail.get` reads none of them: it marks each, and
/// its answer stays the size of the message's own list. One is listed when asked, by `index`.
#[test]
fn many_large_or_many_part_attached_messages_are_marked_and_none_is_read() {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.inbox().unwrap();
    let mut attachments: Vec<Attachment> = (0..6).map(|n| Attachment::new(format!("Batch {n}.eml"), "message/rfc822", of_parts(n, 990))).collect();
    let big = vec![b'a'; crate::cmd::mail::attached::MAX_ATTACHED_MESSAGE + 1];
    attachments.push(Attachment::new("big.eml", "message/rfc822", big));
    let m = Message { folder: inbox, subject: "Fw: six batches".into(), attachments, ..Default::default() };
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    let opened = || crate::cmd::mail::attached::OPENED.with(std::cell::Cell::get);
    let before = opened();
    let got = s.run("mail.get", &json!({"id": id})).unwrap();
    assert_eq!(opened(), before, "mail.get asked for none of them to be read");
    let marked = got["attachments"].as_array().unwrap();
    assert_eq!(marked.len(), 7);
    assert!(marked.iter().all(|a| a["attachedMessage"] == true && a.get("attachments").is_none() && a.get("unread").is_none()), "{got}");
    let text = got.to_string();
    assert!(!text.contains("part-0.txt"), "nothing inside any of them is in the answer");
    assert!(text.len() < 16_000, "the answer stays small: {} bytes", text.len());
    // One of them, asked for: every part it has, by its `inner` number, read for that alone.
    let got = listed(&mut s, id, json!(3));
    assert_eq!(opened(), before + 1);
    let files = got["attachments"].as_array().unwrap();
    assert_eq!(files.len(), 990, "{}", files.len());
    assert_eq!((files[989]["inner"].as_u64(), files[989]["name"].as_str()), (Some(989), Some("part-989.txt")));
    // The large one is refused, never listed as having no files.
    let e = s.run("mail.get", &json!({"id": id, "index": 6})).unwrap_err();
    assert!(e.to_string().contains("larger than 64 MB"), "{e}");
}

/// #3139, benandez on #3078: an attached message with more parts than the reader takes is refused by
/// `mail.get` with `index`, never listed in part. Save All saves what was read and says that others
/// may be missing; one file named by its number, and the attached message whole, are saved as ever.
#[test]
fn an_attached_message_cut_short_is_refused_never_listed_in_part() {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.inbox().unwrap();
    let whole = of_parts(1, 1_200);
    // Nothing but parts nested past the limit: none of its files is reached.
    let mut deep = b"Subject: Deep\r\n".to_vec();
    for i in 0..40 {
        deep.extend_from_slice(format!("Content-Type: multipart/mixed; boundary=\"d{i}\"\r\n\r\n--d{i}\r\n").as_bytes());
    }
    deep.extend_from_slice(b"Content-Type: text/plain; name=\"a.txt\"\r\nContent-Disposition: attachment\r\n\r\nx\r\n");
    let attachments = vec![
        Attachment::new("Many.eml", "message/rfc822", whole.clone()),
        Attachment::new("Few.eml", "message/rfc822", of_parts(2, 3)),
        Attachment::new("Deep.eml", "message/rfc822", deep),
    ];
    let id = mb.add_message(Message { folder: inbox, subject: "Fw: many".into(), attachments, ..Default::default() }).unwrap();
    let mut s = Session::new(mb);
    for index in [0, 2] {
        let e = s.run("mail.get", &json!({"id": id, "index": index})).unwrap_err().to_string();
        assert!(e.contains("more parts than MailCraft reads"), "{index}: {e}");
        assert!(s.attached_files(id, index).unwrap().cut);
    }
    assert_eq!(listed(&mut s, id, json!(1))["attachments"].as_array().unwrap().len(), 3, "one read whole is listed");
    assert!(!s.attached_files(id, 1).unwrap().cut);
    // The message they are attached to was read whole, and says nothing of the kind.
    assert!(s.run("mail.get", &json!({"id": id})).unwrap().get("partsCut").is_none());
    let all = s.run("mail.saveAllAttachments", &json!({"id": id, "index": 0})).unwrap();
    assert_eq!((all["partsCut"].as_bool(), all["saved"].as_u64().is_some_and(|n| n > 900 && n < 1_200)), (Some(true), true));
    let few = s.run("mail.saveAllAttachments", &json!({"id": id, "index": 1})).unwrap();
    assert_eq!((few.get("partsCut"), few["saved"].as_u64()), (None, Some(3)));
    let none = s.run("mail.saveAllAttachments", &json!({"id": id, "index": 2})).unwrap_err().to_string();
    assert!(none.contains("may be missing") && !none.contains("no files"), "{none}");
    let one = s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": 5})).unwrap();
    assert_eq!((one["name"].as_str(), data(&one)), (Some("part-5.txt"), b"Part 5.".to_vec()));
    assert_eq!(data(&s.run("mail.saveAttachment", &json!({"id": id, "index": 0})).unwrap()), whole);
}

#[test]
fn a_file_inside_is_saved_by_its_number_under_a_safe_name() {
    let (mut s, id) = session();
    let saved = s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": 0})).unwrap();
    assert_eq!((saved["name"].as_str(), data(&saved)), (Some("plans.pdf"), plans_pdf()));
    // The answer names the file it is, for an agent's bridge to check (CodeRabbit on #3078).
    assert_eq!(saved["inner"], 0);
    // The name the sender wrote doesn't leave the folder.
    let notes = s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": 2})).unwrap();
    assert_eq!((notes["name"].as_str(), data(&notes)), (Some("notes.txt"), b"Bring the drawings.".to_vec()));
    let tmp = Temp::new("one");
    let path = tmp.0.join("plans.pdf");
    let written = s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": 0, "path": path})).unwrap();
    assert_eq!(written["inner"], 0);
    assert_eq!(std::fs::read(&path).unwrap(), plans_pdf());
    // Without `inner`, the attached message is saved whole, as before.
    let whole = s.run("mail.saveAttachment", &json!({"id": id, "index": 0})).unwrap();
    assert_eq!(data(&whole), forwarded(&plans_pdf()));
    assert!(whole.get("inner").is_none());
}

#[test]
fn a_file_inside_is_opened_by_what_its_own_name_says() {
    let (mut s, id) = session();
    // A program is refused, whatever the attached message around it is.
    let program = s.run("mail.openAttachment", &json!({"id": id, "index": 0, "inner": 1})).unwrap_err();
    assert!(matches!(&program, CmdError::Failed(t) if t.contains("setup.exe")), "{program}");
    // A PDF is the window's to open.
    let pdf = s.run("mail.openAttachment", &json!({"id": id, "index": 0, "inner": 0})).unwrap_err();
    assert!(matches!(pdf, CmdError::Disabled(_)), "{pdf}");
}

/// #3112, #2167: an attached message is saved as a message's file, `.eml`, whatever its own name
/// says, so that one a sender named by its subject alone isn't saved as a file of no known kind.
#[test]
fn an_attached_message_is_saved_as_a_message_file() {
    let (mut s, id) = session();
    let m = s.mailbox.message_mut(id).unwrap();
    m.attachments[0].name = "Отчет - Проект".into();
    m.attachments.push(Attachment::new("message.eml", "message/rfc822", forwarded(&plans_pdf())));
    m.attachments.push(Attachment::new("../../Plans.EML", "message/rfc822", forwarded(&plans_pdf())));
    m.attachments.push(Attachment::new("  ", "message/rfc822", forwarded(&plans_pdf())));
    let name = |s: &mut Session, index: usize| s.run("mail.saveAttachment", &json!({"id": id, "index": index})).unwrap()["name"].clone();
    assert_eq!(name(&mut s, 0), "Отчет - Проект.eml");
    // One stored before #3112 under `message.eml` goes by its subject, as it is shown.
    assert_eq!(name(&mut s, 2), "The plans.eml");
    assert_eq!(name(&mut s, 3), "Plans.eml");
    assert_eq!(name(&mut s, 4), "message.eml");
    // Any other file as before.
    assert_eq!(name(&mut s, 1), "cover.pdf");
    let all = s.run("mail.saveAllAttachments", &json!({"id": id})).unwrap();
    assert_eq!(
        all["files"].as_array().unwrap().iter().filter_map(|f| f["name"].as_str()).collect::<Vec<_>>(),
        ["Отчет - Проект.eml", "cover.pdf", "The plans.eml", "Plans.eml", "message.eml"]
    );
    // With no subject to go by, it keeps `message.eml`.
    s.mailbox.message_mut(id).unwrap().attachments[2] = Attachment::new("message.eml", "message/rfc822", b"X-Note: none\r\n\r\nNo subject.".to_vec());
    assert_eq!(name(&mut s, 2), "message.eml");
}

#[test]
fn save_all_by_index_saves_the_files_of_the_attached_message() {
    let (mut s, id) = session();
    let all = s.run("mail.saveAllAttachments", &json!({"id": id, "index": 0})).unwrap();
    assert_eq!(all["saved"], 3);
    let files = all["files"].as_array().unwrap();
    assert_eq!(
        files.iter().map(|f| (f["inner"].as_u64(), f["name"].as_str())).collect::<Vec<_>>(),
        [(Some(0), Some("plans.pdf")), (Some(1), Some("setup.exe")), (Some(2), Some("notes.txt"))]
    );
    assert_eq!(data(&files[0]), plans_pdf());
    let tmp = Temp::new("all");
    let folder = tmp.0.join("out");
    std::fs::create_dir_all(&folder).unwrap();
    s.run("mail.saveAllAttachments", &json!({"id": id, "index": 0, "path": folder})).unwrap();
    let mut written: Vec<String> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    written.sort();
    assert_eq!(written, ["notes.txt", "plans.pdf", "setup.exe"]);
    // Nothing was written beside the folder.
    assert_eq!(std::fs::read_dir(&tmp.0).unwrap().count(), 1);
    // Without `index`, the message's own files, as before.
    let own = s.run("mail.saveAllAttachments", &json!({"id": id})).unwrap();
    assert_eq!(own["files"].as_array().unwrap().iter().filter_map(|f| f["index"].as_u64()).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn anything_but_a_file_inside_an_attached_message_is_refused() {
    let (mut s, id) = session();
    let refused = |s: &mut Session, command: &str, params: Value| s.run(command, &params).is_err();
    // A PDF has nothing inside it.
    assert!(refused(&mut s, "mail.saveAttachment", json!({"id": id, "index": 1, "inner": 0})));
    assert!(refused(&mut s, "mail.saveAllAttachments", json!({"id": id, "index": 1})));
    assert!(s.attached_files(id, 1).unwrap_err().to_string().contains("isn't an attached message"));
    // No such file inside, nor such attachment.
    assert!(refused(&mut s, "mail.saveAttachment", json!({"id": id, "index": 0, "inner": 3})));
    assert!(refused(&mut s, "mail.openAttachment", json!({"id": id, "index": 0, "inner": 3})));
    assert!(refused(&mut s, "mail.saveAttachment", json!({"id": id, "index": 2, "inner": 0})));
    assert!(refused(&mut s, "mail.saveAllAttachments", json!({"id": id, "index": 2})));
    // `inner` and `index` that aren't whole numbers are refused, never taken for the message.
    for junk in [json!(null), json!("0"), json!(-1), json!(0.5), json!([0]), json!(true)] {
        let e = s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": junk})).unwrap_err();
        assert!(matches!(e, CmdError::Params(_)), "{junk}: {e}");
        assert!(refused(&mut s, "mail.openAttachment", json!({"id": id, "index": 0, "inner": junk})), "{junk}");
        assert!(refused(&mut s, "mail.saveAllAttachments", json!({"id": id, "index": junk})), "{junk}");
    }
}

#[test]
fn an_attached_message_that_isnt_a_message_lists_nothing_and_saves_nothing() {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.inbox().unwrap();
    // Said to be a message, and nothing of the kind: read as a message of no files.
    let m = Message {
        folder: inbox,
        attachments: vec![Attachment::new("odd.eml", "message/rfc822", vec![0xFF, 0x00, b'-', b'-', 0xFE])],
        ..Default::default()
    };
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    assert_eq!(listed(&mut s, id, json!(0))["attachments"], json!([]));
    assert!(s.run("mail.saveAllAttachments", &json!({"id": id, "index": 0})).is_err());
    assert!(s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": 0})).is_err());
}

/// An Italian certified mail (PEC), shaped as the provider sends it (#3026): a signed envelope
/// whose mixed part has the delivery notice, the sender's message as `postacert.eml` (shown in
/// place, with a name) and the delivery data. Taken in through the parser as any message is.
fn pec(inner: &[u8]) -> Vec<u8> {
    let mut raw = b"From: Posta Certificata <posta-certificata@pec.example>\r\n\
        To: ada@pec.example\r\n\
        Subject: POSTA CERTIFICATA: The plans\r\n\
        Date: Tue, 3 Nov 2026 10:05:00 +0000\r\n\
        Message-ID: <opec-1@pec.example>\r\n\
        MIME-Version: 1.0\r\n\
        Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; micalg=sha-256; boundary=\"signed\"\r\n\
        \r\n\
        --signed\r\n\
        Content-Type: multipart/mixed; boundary=\"mixed\"\r\n\
        \r\n\
        --mixed\r\n\
        Content-Type: multipart/alternative; boundary=\"alt\"\r\n\
        \r\n\
        --alt\r\n\
        Content-Type: text/plain; charset=utf-8\r\n\
        \r\n\
        Messaggio di posta certificata\r\n\
        --alt\r\n\
        Content-Type: text/html; charset=utf-8\r\n\
        \r\n\
        <p>Messaggio di posta certificata</p>\r\n\
        --alt--\r\n\
        --mixed\r\n\
        Content-Type: message/rfc822; name=\"postacert.eml\"\r\n\
        Content-Disposition: inline; filename=\"postacert.eml\"\r\n\
        \r\n"
        .to_vec();
    raw.extend_from_slice(inner);
    raw.extend_from_slice(
        b"\r\n--mixed\r\n\
        Content-Type: application/xml; name=\"daticert.xml\"\r\n\
        Content-Disposition: inline; filename=\"daticert.xml\"\r\n\
        \r\n\
        <postacert tipo=\"posta-certificata\"/>\r\n\
        --mixed--\r\n\
        --signed\r\n\
        Content-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\n\
        Content-Disposition: attachment; filename=\"smime.p7s\"\r\n\
        Content-Transfer-Encoding: base64\r\n\
        \r\n\
        MIAGCSqGSIb3DQEHAqCAMIACAQEx\r\n\
        --signed--\r\n",
    );
    raw
}

/// Review of #3078: a whole PEC message, read by the parser rather than made by hand, reaches
/// the PDF inside its `postacert.eml`, as `mail.get` lists it and `mail.saveAttachment` saves it.
#[test]
fn a_certified_mails_postacert_eml_reaches_the_pdf_inside_it() {
    let mut mb = Mailbox::with_local_account("Ada", "ada@pec.example");
    let inbox = mb.inbox().unwrap();
    let m = Message { folder: inbox, ..mailcraft_mime_model::parse(&pec(&forwarded(&plans_pdf()))) };
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    let got = s.run("mail.get", &json!({"id": id})).unwrap();
    let attachments = got["attachments"].as_array().unwrap();
    let at = attachments.iter().position(|a| a["name"] == "postacert.eml").unwrap_or_else(|| panic!("{got}"));
    assert_eq!(attachments[at]["attachedMessage"], true, "{got}");
    let got = listed(&mut s, id, json!(at));
    assert_eq!(got["attachments"][0]["name"], "plans.pdf", "{got}");
    let saved = s.run("mail.saveAttachment", &json!({"id": id, "index": at, "inner": 0})).unwrap();
    assert_eq!((saved["name"].as_str(), data(&saved)), (Some("plans.pdf"), plans_pdf()));
    let all = s.run("mail.saveAllAttachments", &json!({"id": id, "index": at})).unwrap();
    let names: Vec<&str> = all["files"].as_array().unwrap().iter().filter_map(|f| f["name"].as_str()).collect();
    assert_eq!(names, ["plans.pdf", "setup.exe", "notes.txt"]);
}

/// Review of #3078: a message attached inside the attached message is one of its files, listed
/// and saved whole; what is inside that one isn't reached from here (one level down).
#[test]
fn a_message_attached_inside_the_attached_message_is_saved_as_a_file() {
    let deeper = forwarded(&plans_pdf());
    let mut outer = b"From: Cy Cole <cy@example.net>\r\n\
        Subject: Fw: Fw: The plans\r\n\
        MIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"cy\"\r\n\
        \r\n\
        --cy\r\n\
        Content-Type: text/plain\r\n\
        \r\n\
        See below.\r\n\
        --cy\r\n\
        Content-Type: message/rfc822; name=\"The plans.eml\"\r\n\
        Content-Disposition: attachment; filename=\"The plans.eml\"\r\n\
        \r\n"
        .to_vec();
    outer.extend_from_slice(&deeper);
    outer.extend_from_slice(b"\r\n--cy--\r\n");
    let (mut s, id) = session();
    s.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("Fw The plans.eml", "message/rfc822", outer);
    let got = listed(&mut s, id, json!(0));
    let inner = &got["attachments"];
    assert_eq!((inner[0]["name"].as_str(), inner[0]["mime"].as_str()), (Some("The plans.eml"), Some("message/rfc822")), "{got}");
    assert!(inner[0].get("attachments").is_none() && inner[0].get("attachedMessage").is_none(), "one level down only");
    let saved = s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": 0})).unwrap();
    assert_eq!(saved["name"], "The plans.eml");
    assert!(data(&saved).starts_with(b"From: Bo Brandt"));
}

/// Review of #3078: an attached message larger than MAX_ATTACHED_MESSAGE is marked, its list is
/// refused, never given as having no files, and nothing inside it is saved.
#[test]
fn an_attached_message_too_large_to_read_is_refused_never_listed_as_empty() {
    let (mut s, id) = session();
    let big = vec![b'a'; crate::cmd::mail::attached::MAX_ATTACHED_MESSAGE + 1];
    s.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("big.eml", "message/rfc822", big);
    let got = s.run("mail.get", &json!({"id": id})).unwrap();
    assert_eq!(got["attachments"][0]["attachedMessage"], true);
    let e = s.run("mail.get", &json!({"id": id, "index": 0})).unwrap_err();
    assert!(e.to_string().contains("larger than 64 MB"), "{e}");
    let err = s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": 0})).unwrap_err();
    assert!(err.to_string().contains("larger than 64 MB"), "{err}");
}

/// #3112: an attached message read as a message file, to be shown in a window of its own; and
/// one inside it. Anything else, too large, or not here, is refused.
#[test]
fn an_attached_message_is_read_as_a_message_file_and_nothing_else_is() {
    use crate::cmd::mail::attached::message_file;
    let (mut s, id) = session();
    let bytes = s.attached_message_bytes(id, 0, None).unwrap();
    let m = message_file(&bytes).unwrap();
    assert_eq!((m.subject.as_str(), m.id), ("The plans", 0));
    // Its files' names as they came; made safe where they are shown or saved.
    let saved: Vec<String> = m.listed_attachments().map(|(_, a)| crate::cmd::mail::attached::saved_name(a)).collect();
    assert_eq!(saved, ["plans.pdf", "setup.exe", "notes.txt"]);
    assert!(bytes.starts_with(b"From: Bo Brandt"));
    // Not an attached message, no such attachment, no such message.
    assert!(s.attached_message_bytes(id, 1, None).is_err());
    assert!(s.attached_message_bytes(id, 9, None).is_err());
    assert!(s.attached_message_bytes(987_654, 0, None).is_err());
    // A file inside that isn't a message, or isn't there.
    let err = s.attached_message_bytes(id, 0, Some(0)).unwrap_err();
    assert_eq!(err.to_string(), "file 0 of the attached message isn't a message");
    assert!(s.attached_message_bytes(id, 0, Some(9)).is_err());
    // A message attached inside it: read as one.
    let mut outer = b"From: Cy Cole <cy@example.net>\r\nSubject: Fw: Fw: The plans\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"cy\"\r\n\r\n--cy\r\nContent-Type: message/rfc822\r\n\r\n".to_vec();
    outer.extend_from_slice(&forwarded(&plans_pdf()));
    outer.extend_from_slice(b"\r\n--cy--\r\n");
    s.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("Fw The plans", "message/rfc822", outer);
    assert_eq!(message_file(&s.attached_message_bytes(id, 0, Some(0)).unwrap()).unwrap().subject, "The plans");
    // Too large to read.
    let big = vec![b'a'; crate::cmd::mail::attached::MAX_ATTACHED_MESSAGE + 1];
    s.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("big.eml", "message/rfc822", big);
    assert!(s.attached_message_bytes(id, 0, None).unwrap_err().to_string().contains("larger than 64 MB"));
    let big = &s.mailbox.message(id).unwrap().attachments[0].data;
    assert!(message_file(big).unwrap_err().to_string().contains("larger than 64 MB"));
    // Bytes that aren't here.
    let a = &mut s.mailbox.message_mut(id).unwrap().attachments[0];
    (a.data, a.kept) = (Default::default(), Some(mailcraft_model::ContentRef { sha256: [7; 32], len: 10 }));
    assert!(s.attached_message_bytes(id, 0, None).is_err());
}

/// malard on #3115: attached messages that read alike are numbered in the order the message lists
/// them, without regard to case, and never to a name another of them already has.
#[test]
fn attached_message_names_that_read_alike_are_numbered() {
    let names = |list: &[&str]| crate::cmd::mail::attached::numbered(&list.iter().map(|n| n.to_string()).collect::<Vec<_>>(), &[]);
    assert_eq!(names(&["Site visit.eml", "Other.eml"]), ["Site visit.eml", "Other.eml"]);
    assert_eq!(
        names(&["Site visit.eml", "Site visit.eml", "site visit.eml", "Site visit (2).eml"]),
        ["Site visit.eml", "Site visit (3).eml", "site visit (4).eml", "Site visit (2).eml"]
    );
    assert_eq!(names(&["notes", "notes", ".eml", ".eml"]), ["notes", "notes (2)", ".eml", ".eml (2)"]);
    assert_eq!(names(&[]), Vec::<String>::new());
    // However many, each is told apart, and each is one number on from the last.
    let many = names(&vec!["Same.eml"; 500]);
    assert_eq!(many.iter().map(|n| n.to_lowercase()).collect::<std::collections::HashSet<_>>().len(), 500);
    assert_eq!((many[1].as_str(), many[499].as_str()), ("Same (2).eml", "Same (500).eml"));
}

/// CodeRabbit on #3115: a number doesn't give an attached message the name of a file beside it
/// that isn't one, in Save As or in Save All.
#[test]
fn an_attached_message_is_never_numbered_to_another_files_name() {
    let (mut s, id) = session();
    let file = |name: &str, mime: &str| Attachment::new(name, mime, forwarded(&plans_pdf()));
    let save = |s: &mut Session| -> Vec<String> {
        let each: Vec<String> = (0..s.mailbox.message(id).unwrap().attachments.len())
            .map(|i| s.run("mail.saveAttachment", &json!({"id": id, "index": i})).unwrap()["name"].as_str().unwrap().to_string())
            .collect();
        let all = s.run("mail.saveAllAttachments", &json!({"id": id})).unwrap();
        let all: Vec<String> = all["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(each, all, "saved one by one as saved together");
        each
    };
    s.mailbox.message_mut(id).unwrap().attachments =
        vec![file("Topic (2).eml", "application/octet-stream"), file("Topic.eml", "message/rfc822"), file("Topic.eml", "message/rfc822")];
    assert_eq!(save(&mut s), ["Topic (2).eml", "Topic.eml", "Topic (3).eml"]);
    // The file beside it has the name itself, whatever its letter case and wherever it is listed.
    s.mailbox.message_mut(id).unwrap().attachments = vec![file("Topic.eml", "message/rfc822"), file("topic.EML", "application/octet-stream")];
    assert_eq!(save(&mut s), ["Topic (2).eml", "topic.EML"]);
    // Two files beside it that have the name: Save All numbers the second of them, and the message
    // comes after both, wherever it is listed.
    let (plain, message) = ("application/octet-stream", "message/rfc822");
    for kinds in [[plain, plain, message], [message, plain, plain], [plain, message, plain]] {
        s.mailbox.message_mut(id).unwrap().attachments = kinds.map(|mime| file("Topic.eml", mime)).into();
        let at = kinds.iter().position(|kind| *kind == message).unwrap();
        assert_eq!(s.run("mail.saveAttachment", &json!({"id": id, "index": at})).unwrap()["name"], "Topic (3).eml", "{kinds:?}");
        let dir = Temp::new("two-beside");
        let all = s.run("mail.saveAllAttachments", &json!({"id": id, "path": dir.0})).unwrap();
        let mut all: Vec<&str> = all["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(all.remove(at), "Topic (3).eml", "{kinds:?}");
        assert_eq!(all, ["Topic.eml", "Topic (2).eml"], "{kinds:?}");
    }
}

/// CodeRabbit on #3115: a subject of characters of several bytes each makes a name a folder takes
/// (255 bytes on most systems), its `.eml` kept, numbered too.
#[test]
fn an_attached_messages_name_is_short_enough_for_a_folder() {
    use crate::cmd::mail::attached::message_save_name;
    let (mut s, id) = session();
    let subject = "\u{1f4d0}".repeat(80);
    assert_eq!(message_save_name(&format!("{subject}.eml")), format!("{}.eml", "\u{1f4d0}".repeat(50)));
    // Never cut inside a character; a name of plain letters is as it was.
    assert_eq!(message_save_name(&format!("a{subject}")), format!("a{}.eml", "\u{1f4d0}".repeat(49)));
    assert_eq!(message_save_name(&"n".repeat(80)), format!("{}.eml", "n".repeat(80)));
    assert_eq!(message_save_name(""), "message.eml");
    let file = || Attachment::new(format!("{subject}.eml"), "message/rfc822", forwarded(&plans_pdf()));
    s.mailbox.message_mut(id).unwrap().attachments = vec![file(), file()];
    let dir = Temp::new("long-names");
    let saved = s.run("mail.saveAllAttachments", &json!({"id": id, "path": dir.0})).unwrap();
    let names: Vec<&str> = saved["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 2, "{saved}");
    assert!(names[0].ends_with(".eml") && names[1].ends_with(" (2).eml") && names.iter().all(|n| n.len() <= 255), "{saved}");
}

/// CodeRabbit on #3115: the files inside an attached message are saved under the names a
/// message-file window saves them under: an attached message among them short enough for a folder,
/// ending in `.eml`, and numbered where two read alike; one by one as by Save All.
#[test]
fn a_message_inside_an_attached_message_is_saved_under_a_name_a_folder_takes() {
    let (mut s, id) = session();
    let subject = "\u{1f4d0}".repeat(80);
    let nested = format!("--cy\r\nContent-Type: message/rfc822\r\n\r\nFrom: Bo <bo@example.org>\r\nSubject: {subject}\r\n\r\nHi.\r\n");
    let bare = "--cy\r\nContent-Type: message/global; name=\"Topic\"\r\n\r\nFrom: Bo <bo@example.org>\r\n\r\nHi.\r\n";
    let outer = format!(
        "From: Cy Cole <cy@example.net>\r\nSubject: Fw\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"cy\"\r\n\r\n{nested}{nested}{bare}--cy--\r\n"
    );
    s.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("Fw.eml", "message/rfc822", outer.into_bytes());
    let short = "\u{1f4d0}".repeat(50);
    let expected = [format!("{short}.eml"), format!("{short} (2).eml"), "Topic.eml".to_string()];
    let dir = Temp::new("inner-names");
    let all = s.run("mail.saveAllAttachments", &json!({"id": id, "index": 0, "path": dir.0})).unwrap();
    assert_eq!(all["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect::<Vec<_>>(), expected, "{all}");
    for (inner, name) in expected.iter().enumerate() {
        assert_eq!(s.run("mail.saveAttachment", &json!({"id": id, "index": 0, "inner": inner})).unwrap()["name"], name.as_str());
        assert_eq!(&s.attached_files(id, 0).unwrap()[inner].saved, name, "listed by the name it is saved under");
    }
    // What the message says is still what `mail.get` lists.
    assert_eq!(listed(&mut s, id, json!(0))["attachments"][2]["name"], "Topic");
}

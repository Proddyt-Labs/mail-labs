// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A draft or a sent message another program wrote, opened to be written again (#2579): a picture
//! its HTML shows by `cid:` stays in the text whatever its Content-ID looks like (Outlook's
//! `image001.png@…`), checked as any picture a draft hands back is, and goes out again under a
//! Content-ID of this program's.

use mailcraft_model::pictures::FIRST_ID;
use mailcraft_model::{Attachment, Body, FolderKind, Id, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{Compose, Session, sample};

/// A Content-ID as Outlook writes one for a picture in the text.
const OUTLOOK_CID: &str = "image001.png@01DA2B3C.4D5E6F70";

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn compose(s: &Session) -> &Compose {
    s.compose.as_ref().unwrap()
}

/// The bytes of a PNG file (as far as its first bytes say), `extra` of `fill` after them.
fn png(extra: usize, fill: u8) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\nIHDR....".to_vec();
    v.resize(v.len() + extra, fill);
    v
}

fn inline(cid: &str, name: &str, data: Vec<u8>) -> Attachment {
    Attachment { content_id: cid.into(), inline: true, ..Attachment::new(name, "image/png", data) }
}

/// A message another program wrote, with `html` and `parts`, in the default account's folder of
/// `kind` (a draft in Drafts).
fn written_elsewhere(s: &mut Session, kind: FolderKind, html: &str, parts: Vec<Attachment>) -> Id {
    let account = s.mailbox.default_account().unwrap();
    let (account, from) = (account.id, account.email.clone());
    let folder = s.mailbox.folder_of_kind(account, kind).unwrap();
    let m = Message {
        account,
        folder,
        draft: kind == FolderKind::Drafts,
        from: mailcraft_model::Address::new("", &from),
        to: vec![mailcraft_model::Address::new("", "maya@lumen.example")],
        subject: "Chart".into(),
        message_id: "elsewhere.1@example.org".into(),
        body: Body { text: "See the chart".into(), html: Some(format!("<html><body>{html}</body></html>")) },
        attachments: parts,
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

/// The saved draft of the message being written.
fn saved(s: &mut Session) -> Message {
    run(s, "compose.saveDraft", json!({}));
    let id = compose(s).draft.expect("saved");
    s.mailbox.message(id).unwrap().clone()
}

/// The issue as reported: an Outlook message file (`multipart/related`, the picture `inline`
/// under Outlook's Content-ID) imported into Drafts and opened in the editor.
#[test]
fn a_picture_of_an_imported_draft_stays_in_the_text_whatever_its_content_id() {
    let mut s = session();
    let account = s.mailbox.default_account().unwrap().id;
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let picture = png(40, 7);
    let eml = format!(
        "From: Avery Quinn <avery@lumen.example>\r\n\
         To: Maya Okafor <maya@lumen.example>\r\n\
         Subject: Chart\r\n\
         Date: Wed, 14 Oct 2026 15:00:00 +0000\r\n\
         Message-ID: <outlook.2579@example.org>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/related; boundary=\"rel\"; type=\"multipart/alternative\"\r\n\
         \r\n\
         --rel\r\n\
         Content-Type: multipart/alternative; boundary=\"alt\"\r\n\
         \r\n\
         --alt\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         See the chart [cid:{OUTLOOK_CID}]\r\n\
         --alt\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         \r\n\
         <html><body><p>See the chart<img src=\"cid:{OUTLOOK_CID}\" alt=\"Chart\" width=\"120\"></p></body></html>\r\n\
         --alt--\r\n\
         --rel\r\n\
         Content-Type: image/png; name=\"image001.png\"\r\n\
         Content-Description: image001.png\r\n\
         Content-Disposition: inline; filename=\"image001.png\"\r\n\
         Content-ID: <{OUTLOOK_CID}>\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {data}\r\n\
         --rel--\r\n",
        data = mailcraft_charset::base64::STANDARD.encode(&picture),
    );
    let data = mailcraft_charset::base64::STANDARD.encode(eml.as_bytes());
    let r = run(&mut s, "file.import", json!({"name": "chart.eml", "data": data, "folder": drafts}));
    let draft = r["ids"][0].as_u64().unwrap();
    let m = s.mailbox.message(draft).unwrap();
    assert!(m.draft, "imported as a draft");
    assert!(m.attachments.iter().any(|a| a.inline && a.content_id == OUTLOOK_CID), "{:?}", m.attachments);

    run(&mut s, "mail.editDraft", json!({"id": draft}));
    let c = compose(&s);
    assert_eq!(c.pictures.len(), 1, "the picture is the text's: {:?}", c.attachments);
    let p = &c.pictures[0];
    assert!(p.id >= FIRST_ID, "{}", p.id);
    assert_eq!((p.data.as_slice(), p.name.as_str(), p.alt.as_str(), p.width), (picture.as_slice(), "image001.png", "Chart", Some(120)));
    assert_eq!(c.body.text().pictures(), vec![p.id], "where it was in the text");
    assert!(c.attachments.is_empty(), "not an attachment: {:?}", c.attachments);

    // Saved again, it is a picture of this program's: one inline part the HTML names by its own
    // Content-ID, nothing left of Outlook's.
    let m = saved(&mut s);
    let parts: Vec<&Attachment> = m.attachments.iter().collect();
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert!(parts[0].inline && parts[0].content_id.starts_with("pic-") && parts[0].data.as_slice() == picture.as_slice(), "{parts:?}");
    let html = m.body.html.as_deref().unwrap();
    assert!(html.contains(&format!("cid:{}", parts[0].content_id)) && !html.contains(OUTLOOK_CID), "{html}");
}

/// The shape a reply Outlook for Mac saves in a Microsoft 365 Drafts folder comes down in (its
/// MIME through Graph): `multipart/alternative` around `multipart/related`, two pictures pasted
/// into the text under bare GUID Content-IDs, each `<img>` with a width and a style, and Outlook
/// for Mac's container for the original below.
#[test]
fn a_reply_outlook_for_mac_saved_on_the_server_keeps_its_pasted_pictures_in_the_text() {
    const FIRST: &str = "0A1B2C3D-4E5F-4061-8273-94A5B6C7D8E9";
    const SECOND: &str = "F0E1D2C3-B4A5-4697-8879-6A5B4C3D2E1F";
    let mut s = session();
    let account = s.mailbox.default_account().unwrap().id;
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let (one, two) = (png(60, 1), png(30, 2));
    let b64 = |v: &[u8]| mailcraft_charset::base64::STANDARD.encode(v);
    let eml = format!(
        "From: Avery Quinn <avery@lumen.example>\r\n\
         To: Maya Okafor <maya@lumen.example>\r\n\
         Subject: Re: The list\r\n\
         Date: Mon, 14 Dec 2026 21:13:15 +0000\r\n\
         Message-ID: <mac.2579@example.org>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/alternative; boundary=\"alt\"\r\n\
         \r\n\
         --alt\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Tested, it works:\r\n\
         --alt\r\n\
         Content-Type: multipart/related; boundary=\"rel\"; type=\"text/html\"\r\n\
         \r\n\
         --rel\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         \r\n\
         <html><body><div>Tested, it works:</div>\
         <div><img style=\"width: 676px; max-width: 100%;\" width=\"676\" src=\"cid:{FIRST}\"></div>\
         <div><img style=\"width: 434px; max-width: 100%;\" width=\"434\" src=\"cid:{SECOND}\"></div>\
         <div id=\"mail-editor-reference-message-container\"><div><b>From:</b> Maya Okafor</div><p>The list</p></div>\
         </body></html>\r\n\
         --rel\r\n\
         Content-Type: image/png; name=\"image.png\"\r\n\
         Content-Disposition: inline; filename=\"image.png\"\r\n\
         Content-ID: <{FIRST}>\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {one}\r\n\
         --rel\r\n\
         Content-Type: image/png; name=\"image.png\"\r\n\
         Content-Disposition: inline; filename=\"image.png\"\r\n\
         Content-ID: <{SECOND}>\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {two}\r\n\
         --rel--\r\n\
         --alt--\r\n",
        one = b64(&one),
        two = b64(&two),
    );
    let r = run(&mut s, "file.import", json!({"name": "reply.eml", "data": b64(eml.as_bytes()), "folder": drafts}));
    let draft = r["ids"][0].as_u64().unwrap();
    assert!(s.mailbox.message(draft).unwrap().attachments.iter().all(|a| a.inline), "two inline parts");

    run(&mut s, "mail.editDraft", json!({"id": draft}));
    let c = compose(&s);
    assert!(c.attachments.is_empty(), "neither is an attachment: {:?}", c.attachments);
    let got: Vec<(&[u8], Option<u16>)> = c.pictures.iter().map(|p| (p.data.as_slice(), p.width)).collect();
    assert_eq!(got, vec![(one.as_slice(), Some(676)), (two.as_slice(), Some(434))]);
    let ids: Vec<u32> = c.pictures.iter().map(|p| p.id).collect();
    assert_eq!(c.body.text().pictures(), ids, "in the text, in their order");

    // Saved and opened again, they are still the text's.
    let m = saved(&mut s);
    assert_eq!(m.attachments.iter().filter(|a| a.inline && a.content_id.starts_with("pic-")).count(), 2, "{:?}", m.attachments);
    run(&mut s, "compose.close", json!({}));
    run(&mut s, "mail.editDraft", json!({"id": m.id}));
    assert_eq!((compose(&s).pictures.len(), compose(&s).attachments.len()), (2, 0));
}

/// What a picture may not be is refused under any Content-ID, as under this program's own: bytes
/// that are not a picture, a part that is not inline, and an inline part the HTML doesn't show.
/// They stay attachments.
#[test]
fn a_part_under_another_programs_content_id_is_checked_as_any_picture() {
    let mut s = session();
    let script = inline("image001.png@01DA2B3C.4D5E6F70", "a.png", b"<html><script>alert(1)</script>".to_vec());
    let attached = Attachment { content_id: "image002.png@01DA2B3C.4D5E6F70".into(), ..Attachment::new("b.png", "image/png", png(8, 7)) };
    let unshown = inline("image003.png@01DA2B3C.4D5E6F70", "c.png", png(8, 9));
    let html = format!("<div>x<img src=\"cid:{}\"><img src=\"cid:{}\"></div>", script.content_id, attached.content_id);
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, vec![script, attached, unshown]);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s);
    assert!(c.pictures.is_empty() && c.body.text().pictures().is_empty(), "none is taken as a picture: {:?}", c.pictures);
    assert_eq!(c.attachments.len(), 3, "all stay attachments");
}

/// Several pictures under other programs' Content-IDs, one of this program's among them: each its
/// own id, none the id of this program's picture, and a picture put in afterwards takes none of them.
#[test]
fn pictures_under_other_content_ids_each_take_an_id_of_their_own() {
    let mut s = session();
    let ours = format!("pic-{}.draft@mailcraft.invalid", FIRST_ID + 4);
    let parts = vec![
        inline(OUTLOOK_CID, "image001.png", png(10, 1)),
        inline(&ours, "ours.png", png(10, 2)),
        inline("ii_m4x9k2p70@example.org", "photo.png", png(10, 3)),
        inline("sig-3.elsewhere@mailcraft.invalid", "logo.png", png(10, 4)),
    ];
    let html = parts.iter().map(|a| format!("<p>{}<img src=\"cid:{}\"></p>", a.name, a.content_id)).collect::<String>();
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, parts);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s).clone();
    assert_eq!(c.pictures.len(), 4, "every one is the text's: {:?}", c.attachments);
    assert!(c.attachments.is_empty(), "{:?}", c.attachments);
    let shown = c.body.text().pictures();
    assert_eq!(shown.len(), 4);
    assert_eq!(shown[1], FIRST_ID + 4, "this program's keeps its id");
    let mut ids = shown.clone();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 4, "{shown:?}");
    assert!(ids.iter().all(|id| *id >= FIRST_ID), "{shown:?}");
    // Each where it was, with its own bytes.
    for (at, fill) in [(0, 1u8), (1, 2), (2, 3), (3, 4)] {
        let p = c.pictures.iter().find(|p| p.id == shown[at]).unwrap();
        assert_eq!(p.data.as_slice(), png(10, fill).as_slice(), "picture {at}");
    }
    // A new picture takes none of their ids.
    run(&mut s, "insert.picture", json!({"data": mailcraft_charset::base64::STANDARD.encode(png(9, 5))}));
    let mut all: Vec<u32> = compose(&s).pictures.iter().map(|p| p.id).collect();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 5);
    // Saved, five inline parts, each its own Content-ID of this program's.
    let m = saved(&mut s);
    let mut cids: Vec<&str> = m.attachments.iter().filter(|a| a.inline && a.content_id.starts_with("pic-")).map(|a| a.content_id.as_str()).collect();
    assert_eq!((cids.len(), m.attachments.len()), (5, 5), "{:?}", m.attachments);
    cids.sort_unstable();
    cids.dedup();
    assert_eq!(cids.len(), 5);
}

/// A picture the HTML shows twice under one Content-ID is one picture, shown twice, sent once.
#[test]
fn a_picture_shown_twice_is_one_picture() {
    let mut s = session();
    let html = format!("<div>a<img src=\"cid:{OUTLOOK_CID}\">b<img src=\"cid:{OUTLOOK_CID}\"></div>");
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, vec![inline(OUTLOOK_CID, "image001.png", png(12, 7))]);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s);
    assert_eq!(c.pictures.len(), 1, "{:?}", c.attachments);
    let p = c.pictures[0].id;
    assert_eq!(c.body.text().pictures(), vec![p, p]);
    assert!(c.attachments.is_empty(), "{:?}", c.attachments);
    let m = saved(&mut s);
    assert_eq!(m.attachments.len(), 1, "{:?}", m.attachments);
    let html = m.body.html.as_deref().unwrap();
    assert_eq!(html.matches(&format!("cid:{}", m.attachments[0].content_id)).count(), 2, "{html}");
}

/// A draft whose own picture names an id below this program's first is refused as before; a
/// picture under another program's Content-ID beside it still takes an id a picture may have.
#[test]
fn a_picture_under_another_content_id_takes_an_id_a_picture_may_have() {
    let mut s = session();
    let low = inline("pic-5.x@mailcraft.invalid", "low.png", png(8, 1));
    let theirs = inline(OUTLOOK_CID, "image001.png", png(8, 2));
    let html = format!("<div><img src=\"cid:{}\"><img src=\"cid:{}\"></div>", low.content_id, theirs.content_id);
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, vec![low, theirs]);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s);
    assert_eq!(c.pictures.len(), 1, "{:?}", c.pictures);
    assert!(c.pictures[0].id >= FIRST_ID && c.pictures[0].data.as_slice() == png(8, 2).as_slice());
    assert_eq!(c.attachments.len(), 1, "the refused one stays an attachment");
    assert_eq!(c.attachments[0].content_id, "pic-5.x@mailcraft.invalid");
}

/// Resend Message of a message the owner sent from another program: its picture is in the text.
#[test]
fn a_message_sent_from_another_program_is_sent_again_with_its_picture_in_the_text() {
    let mut s = session();
    let html = format!("<div>See the chart<img src=\"cid:{OUTLOOK_CID}\"></div>");
    let id = written_elsewhere(&mut s, FolderKind::Sent, &html, vec![inline(OUTLOOK_CID, "image001.png", png(16, 7))]);
    run(&mut s, "mail.resend", json!({"id": id}));
    let c = compose(&s);
    assert_eq!(c.pictures.len(), 1, "{:?}", c.attachments);
    assert_eq!(c.body.text().pictures(), vec![c.pictures[0].id]);
    assert!(c.attachments.is_empty(), "{:?}", c.attachments);
}

/// The bytes of each part of `m`, in order.
fn parts_of(m: &Message) -> Vec<Vec<u8>> {
    m.attachments.iter().map(|a| a.data.to_vec()).collect()
}

/// The draft another program wrote with `html` and `parts`, opened in the editor and saved again:
/// what the editor had (its pictures, its attachments), and the parts the saved draft has.
fn opened_and_saved(html: &str, parts: Vec<Attachment>) -> (Compose, Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut s = session();
    let id = written_elsewhere(&mut s, FolderKind::Drafts, html, parts);
    let before = parts_of(s.mailbox.message(id).unwrap());
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s).clone();
    (c, before, parts_of(&saved(&mut s)))
}

/// Two parts under one Content-ID another program gave (a picture and a different picture or a
/// file, as a hand-made or broken message can have): the text can't take one without the other
/// leaving the attachments with it, so both stay attachments and every part is saved again.
#[test]
fn a_part_sharing_its_content_id_with_another_is_not_lost() {
    let other = Attachment { content_id: OUTLOOK_CID.into(), ..Attachment::new("notes.pdf", "application/pdf", b"%PDF-1.4 notes".to_vec()) };
    let parts = vec![inline(OUTLOOK_CID, "image001.png", png(8, 1)), inline(OUTLOOK_CID, "image001.png", png(8, 2)), other];
    let (c, before, after) = opened_and_saved(&format!("<p>See<img src=\"cid:{OUTLOOK_CID}\"></p>"), parts);
    assert_eq!(after, before, "every part is saved again");
    assert!(c.pictures.is_empty(), "{:?}", c.pictures);
    assert_eq!(c.attachments.len(), 3, "{:?}", c.attachments);
}

/// Two parts under one Content-ID of this program's own form (`pic-<id>.…`, which this program
/// never gives to two parts), the text showing it once: as under another program's Content-ID,
/// neither is taken, so both stay attachments and both are saved again. (An empty Content-ID is
/// never of this program's form: `an_empty_cid_takes_no_part`.)
#[test]
fn a_part_sharing_this_programs_own_content_id_with_another_is_not_lost() {
    let cid = format!("pic-{FIRST_ID}.chart@example.org");
    let parts = vec![inline(&cid, "chart.png", png(8, 1)), inline(&cid, "chart.png", png(8, 2))];
    let (c, before, after) = opened_and_saved(&format!("<p>See<img src=\"cid:{cid}\"></p>"), parts);
    assert_eq!(after, before, "both parts are saved again");
    assert!(c.pictures.is_empty() && c.body.text().pictures().is_empty(), "{:?}", c.pictures);
    assert_eq!(c.attachments.len(), 2, "{:?}", c.attachments);
}

/// `cid:` with nothing after it names no part: an inline picture without a Content-ID isn't taken
/// by it, and the ordinary files, which have none either, are all saved again.
#[test]
fn an_empty_cid_takes_no_part() {
    let unnamed = Attachment { inline: true, ..Attachment::new("a.png", "image/png", png(8, 3)) };
    let file = Attachment::new("notes.pdf", "application/pdf", b"%PDF-1.4 notes".to_vec());
    let (c, before, after) = opened_and_saved("<p>See<img src=\"cid:\"></p>", vec![unnamed, file]);
    assert_eq!(after, before, "every part is saved again");
    assert!(c.pictures.is_empty(), "{:?}", c.pictures);
    assert_eq!(c.attachments.len(), 2, "{:?}", c.attachments);
}

/// A picture the HTML names only where the text doesn't show it (in a comment) isn't the text's:
/// its part stays an attachment and is saved again, rather than going with nothing showing it.
#[test]
fn a_picture_the_text_does_not_show_stays_an_attachment() {
    let html = format!("<p>See the chart</p><!-- <img src=\"cid:{OUTLOOK_CID}\"> -->");
    let (c, before, after) = opened_and_saved(&html, vec![inline(OUTLOOK_CID, "image001.png", png(8, 1))]);
    assert_eq!(after, before, "the part is saved again");
    assert!(c.pictures.is_empty() && c.body.text().pictures().is_empty(), "{:?}", c.pictures);
    assert_eq!(c.attachments.len(), 1, "{:?}", c.attachments);
}

/// A `pic-` Content-ID whose id isn't a number is another program's: the picture takes a new id
/// above this program's, as any other does.
#[test]
fn a_picture_under_a_pic_content_id_without_a_number_takes_an_id_of_its_own() {
    let mut s = session();
    let ours = inline(&format!("pic-{}.draft@mailcraft.invalid", FIRST_ID + 2), "ours.png", png(8, 1));
    let named = inline("pic-logo@example.org", "logo.png", png(8, 2));
    let html = format!("<div><img src=\"cid:{}\"><img src=\"cid:{}\"></div>", named.content_id, ours.content_id);
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, vec![named, ours]);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s);
    assert!(c.attachments.is_empty(), "{:?}", c.attachments);
    let shown = c.body.text().pictures();
    assert_eq!(shown.len(), 2, "{:?}", c.pictures);
    assert_eq!(shown[1], FIRST_ID + 2, "this program's keeps its id");
    assert!(shown[0] > FIRST_ID + 2, "{shown:?}");
    assert_eq!(c.pictures.iter().find(|p| p.id == shown[0]).unwrap().data.as_slice(), png(8, 2).as_slice());
}

/// Pictures under other programs' Content-IDs that the HTML names only in a comment take nothing
/// of what a message may hold: a picture the text shows after as many of them as a message holds
/// is still the text's, where it was, and they stay attachments and are saved again.
#[test]
fn pictures_named_only_in_a_comment_leave_room_for_one_the_text_shows() {
    use mailcraft_model::pictures::MAX_PICTURES;
    let mut parts: Vec<Attachment> =
        (0..MAX_PICTURES).map(|i| inline(&format!("image{i:03}.png@01DA2B3C.4D5E6F70"), "hidden.png", png(8, u8::try_from(i).unwrap()))).collect();
    let hidden: String = parts.iter().map(|a| format!("<img src=\"cid:{}\">", a.content_id)).collect();
    let shown = inline(&format!("pic-{FIRST_ID}.x@mailcraft.invalid"), "shown.png", png(8, 200));
    let html = format!("<!-- {hidden} --><p>See<img src=\"cid:{}\"></p>", shown.content_id);
    parts.push(shown);
    let (c, mut before, mut after) = opened_and_saved(&html, parts);
    assert_eq!(c.body.text().pictures(), vec![FIRST_ID], "the picture the text shows is the text's: {:?}", c.pictures);
    assert_eq!(c.pictures.len(), 1, "{:?}", c.pictures);
    assert_eq!(c.pictures[0].data.as_slice(), png(8, 200).as_slice());
    assert_eq!(c.attachments.len(), MAX_PICTURES, "the ones in the comment stay attachments");
    assert!(c.attachments.iter().all(|a| a.name == "hidden.png"), "{:?}", c.attachments);
    before.sort_unstable();
    after.sort_unstable();
    assert_eq!(after, before, "every part is saved again");
}

/// An `<img>` in a comment ahead of the one the text shows, under the same Content-ID: the
/// picture is the shown one's, with the description and width that `<img>` gives, whether the
/// Content-ID is another program's or this program's own. A comment runs to `-->` or `--!>`
/// (`-- >` does not end it), as the reading of the text has it (#2788).
#[test]
fn a_picture_named_in_a_comment_first_is_described_by_the_img_the_text_shows() {
    let ours = format!("pic-{FIRST_ID}.x@mailcraft.invalid");
    for cid in [OUTLOOK_CID, ours.as_str()] {
        let visible = format!("<p>See<img src=\"cid:{cid}\" alt=\"Chart\" width=\"120\"></p>");
        for comment in [
            format!("<!-- <img src=\"cid:{cid}\" alt=\"hidden\" width=\"1\"> -->"),
            format!("<!-- -- ><img src=\"cid:{cid}\" alt=\"hidden\" width=\"1\"> --!>"),
        ] {
            let (c, before, after) = opened_and_saved(&format!("{comment}{visible}"), vec![inline(cid, "image001.png", png(8, 1))]);
            assert_eq!(c.pictures.len(), 1, "{cid} {comment}: {:?}", c.attachments);
            let p = &c.pictures[0];
            assert_eq!((p.alt.as_str(), p.width), ("Chart", Some(120)), "{cid} {comment}");
            assert_eq!(c.body.text().pictures(), vec![p.id], "{cid} {comment}");
            assert!(c.attachments.is_empty(), "{cid} {comment}: {:?}", c.attachments);
            assert_eq!(after, before, "{cid} {comment}: the part is saved again");
        }
    }
}

/// Pictures under other programs' Content-IDs in an element the text hides (the `hidden`
/// attribute, `display:none`, a `<template>`) take nothing of what a message may hold (#2579,
/// review of #2764): a picture the text shows after as many of them as a message holds is still
/// the text's and is saved as one, and they stay attachments and are saved again.
#[test]
fn pictures_the_text_hides_leave_room_for_one_the_text_shows() {
    use mailcraft_model::pictures::MAX_PICTURES;
    for wrap in ["<div hidden>{}</div>", "<div style=\"display:none\">{}</div>", "<template>{}</template>"] {
        let mut parts: Vec<Attachment> = (0..MAX_PICTURES)
            .map(|i| inline(&format!("image{i:03}.png@01DA2B3C.4D5E6F70"), "hidden.png", png(8, u8::try_from(i).unwrap())))
            .collect();
        let hidden: String = parts.iter().map(|a| format!("<img src=\"cid:{}\" alt=\"hidden\" width=\"30\">", a.content_id)).collect();
        let shown = inline(&format!("pic-{FIRST_ID}.x@mailcraft.invalid"), "shown.png", png(8, 200));
        let html = format!("{}<p>See<img src=\"cid:{}\" alt=\"Chart\"></p>", wrap.replace("{}", &hidden), shown.content_id);
        parts.push(shown);
        let mut s = session();
        let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, parts);
        let mut before = parts_of(s.mailbox.message(id).unwrap());
        run(&mut s, "mail.editDraft", json!({"id": id}));
        let c = compose(&s).clone();
        assert_eq!(c.body.text().pictures(), vec![FIRST_ID], "{wrap}: the picture the text shows is the text's: {:?}", c.pictures);
        assert_eq!(c.pictures.len(), 1, "{wrap}: {:?}", c.pictures);
        assert_eq!((c.pictures[0].data.as_slice(), c.pictures[0].alt.as_str()), (png(8, 200).as_slice(), "Chart"), "{wrap}");
        assert_eq!(c.attachments.len(), MAX_PICTURES, "{wrap}: the hidden ones stay attachments");
        assert!(c.attachments.iter().all(|a| a.name == "hidden.png"), "{wrap}: {:?}", c.attachments);
        // Saved, the one the text shows is a picture the HTML shows; every part is saved again.
        let m = saved(&mut s);
        let picture = m.attachments.iter().find(|a| a.data.as_slice() == png(8, 200).as_slice()).expect("saved");
        assert!(picture.inline && picture.content_id.starts_with("pic-"), "{wrap}: {picture:?}");
        let html = m.body.html.as_deref().unwrap();
        assert!(html.contains(&format!("cid:{}", picture.content_id)), "{wrap}: {html}");
        let mut after = parts_of(&m);
        before.sort_unstable();
        after.sort_unstable();
        assert_eq!(after, before, "{wrap}: every part is saved again");
    }
}

/// An `<img>` the text hides ahead of the one it shows, under the same Content-ID: the picture is
/// the shown one's, with the description and width that `<img>` gives, whether the Content-ID is
/// another program's or this program's own (#2579, review of #2764).
#[test]
fn a_picture_hidden_first_is_described_by_the_img_the_text_shows() {
    let ours = format!("pic-{FIRST_ID}.x@mailcraft.invalid");
    for cid in [OUTLOOK_CID, ours.as_str()] {
        let visible = format!("<p>See<img src=\"cid:{cid}\" alt=\"Chart\" width=\"120\"></p>");
        for hidden in [
            format!("<div hidden><img src=\"cid:{cid}\" alt=\"hidden\" width=\"30\"></div>"),
            format!("<img hidden src=\"cid:{cid}\" alt=\"hidden\" width=\"30\">"),
            format!("<img style=\"display:none\" src=\"cid:{cid}\" alt=\"hidden\" width=\"30\">"),
            format!("<template><img src=\"cid:{cid}\" alt=\"hidden\" width=\"30\"></template>"),
        ] {
            let (c, before, after) = opened_and_saved(&format!("{hidden}{visible}"), vec![inline(cid, "image001.png", png(8, 1))]);
            assert_eq!(c.pictures.len(), 1, "{cid} {hidden}: {:?}", c.attachments);
            let p = &c.pictures[0];
            assert_eq!((p.alt.as_str(), p.width), ("Chart", Some(120)), "{cid} {hidden}");
            assert_eq!(c.body.text().pictures(), vec![p.id], "{cid} {hidden}");
            assert!(c.attachments.is_empty(), "{cid} {hidden}: {:?}", c.attachments);
            assert_eq!(after, before, "{cid} {hidden}: the part is saved again");
        }
    }
}

/// An `<img>` under another program's Content-ID that the text leaves out where it stands (the tag
/// hidden itself, by its `hidden` attribute, its style or a rule of the message's style sheet; two
/// pixels wide, as a tracker is; inside a hidden element or a `<template>`): the part stays the
/// attachment it was, and the text holds no picture there (#2579, review of #2764).
#[test]
fn a_picture_the_text_leaves_out_where_it_stands_stays_an_attachment() {
    let img = format!("src=\"cid:{OUTLOOK_CID}\" alt=\"Chart\"");
    for html in [
        format!("<p>See<img hidden {img}></p>"),
        format!("<p>See<img style=\"display:none\" {img}></p>"),
        format!("<p>See<img style=\"max-height:0\" {img}></p>"),
        format!("<style>.gone {{ display: none }}</style><p>See<img class=\"gone\" {img}></p>"),
        format!("<p>See<img width=\"1\" {img}></p>"),
        format!("<p>See<img style=\"height:2px\" {img}></p>"),
        format!("<p>See</p><template><img {img}></template>"),
        format!("<p>See</p><div hidden><img {img}></div>"),
        format!("<p>See</p><div style=\"display:none\"><img {img}></div>"),
    ] {
        let (c, before, after) = opened_and_saved(&html, vec![inline(OUTLOOK_CID, "image001.png", png(8, 1))]);
        assert!(c.pictures.is_empty() && c.body.text().pictures().is_empty(), "{html}: {:?}", c.pictures);
        assert_eq!(c.attachments.len(), 1, "{html}: {:?}", c.attachments);
        assert_eq!(after, before, "{html}: the part is saved again");
        assert!(c.body.plain().contains("See"), "{html}");
    }
}

/// A picture this program put in the text and its owner made one or two pixels wide is still the
/// text's when the draft is opened again, as it always was: only another program's picture that
/// small is left out, as the reading of the text leaves it out.
#[test]
fn a_tiny_picture_of_this_programs_own_stays_in_the_text() {
    let cid = format!("pic-{FIRST_ID}.draft@mailcraft.invalid");
    for width in [1, 2] {
        let html = format!("<div>See<img src=\"cid:{cid}\" width=\"{width}\" alt=\"dot\" style=\"border:0\"></div>");
        let (c, _, after) = opened_and_saved(&html, vec![inline(&cid, "dot.png", png(8, 1))]);
        assert_eq!(c.body.text().pictures(), vec![FIRST_ID], "{width}: {:?}", c.attachments);
        assert_eq!(c.pictures[0].width, Some(width), "{width}");
        assert!(c.attachments.is_empty(), "{width}: {:?}", c.attachments);
        assert_eq!(after.len(), 1, "{width}");
    }
}

/// An `<img>` with two `src`s, both naming a part of the draft: the picture the text holds there
/// is the first one's, as the reading of the text shows it (#2579, review of #2764); the other part
/// stays an attachment.
#[test]
fn an_img_with_two_srcs_holds_the_first_ones_picture() {
    const OTHER: &str = "image002.png@01DA2B3C.4D5E6F70";
    let parts = vec![inline(OUTLOOK_CID, "first.png", png(8, 1)), inline(OTHER, "second.png", png(8, 2))];
    for html in [
        format!("<p>See<img src=\"cid:{OUTLOOK_CID}\" src=\"cid:{OTHER}\" alt=\"Chart\"></p>"),
        format!("<p>See<img SRC=cid:{OUTLOOK_CID} alt=\"Chart\" src='cid:{OTHER}'></p>"),
    ] {
        let (c, before, after) = opened_and_saved(&html, parts.clone());
        assert_eq!(c.pictures.len(), 1, "{html}: {:?}", c.pictures);
        assert_eq!(c.pictures[0].data.as_slice(), png(8, 1).as_slice(), "{html}: the first src's picture");
        assert_eq!(c.body.text().pictures(), vec![c.pictures[0].id], "{html}");
        assert_eq!(c.attachments.len(), 1, "{html}: {:?}", c.attachments);
        assert_eq!(c.attachments[0].content_id, OTHER, "{html}");
        assert_eq!(after.len(), before.len(), "{html}: every part is saved again");
    }
}

/// Another program's picture shown once at two pixels or less (as a tracker is, which the text
/// leaves out) and once as a picture: the text holds it where it is a picture, described as that
/// `<img>` describes it, whichever comes first, and nowhere else.
#[test]
fn a_picture_also_shown_as_small_as_a_tracker_is_the_text_where_it_is_a_picture() {
    let tiny = format!("<img src=\"cid:{OUTLOOK_CID}\" alt=\"tiny\" width=\"1\">");
    let visible = format!("<img src=\"cid:{OUTLOOK_CID}\" alt=\"Chart\" width=\"120\">");
    for html in [format!("<p>a{tiny}b{visible}c</p>"), format!("<p>a{visible}b{tiny}c</p>")] {
        let (c, before, after) = opened_and_saved(&html, vec![inline(OUTLOOK_CID, "image001.png", png(8, 1))]);
        assert_eq!(c.pictures.len(), 1, "{html}: {:?}", c.attachments);
        let p = &c.pictures[0];
        assert_eq!((p.alt.as_str(), p.width), ("Chart", Some(120)), "{html}");
        assert_eq!(c.body.text().pictures(), vec![p.id], "{html}: once, where it is a picture");
        assert!(c.attachments.is_empty(), "{html}: {:?}", c.attachments);
        assert_eq!(after, before, "{html}: the part is saved again");
    }
}

/// Text the draft writes as a picture's mark (`&#65532;` around the id its picture is about to be
/// given, ahead of its `<img>`) stays text (review of #2764): the picture stands where its `<img>`
/// is, and is saved there.
#[test]
fn a_mark_the_text_writes_never_moves_another_programs_picture() {
    let mut s = session();
    let html = format!("<p>&#65532;{FIRST_ID}&#65532; before<img src=\"cid:{OUTLOOK_CID}\" alt=\"Chart\"> after</p>");
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, vec![inline(OUTLOOK_CID, "image001.png", png(8, 1))]);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s);
    assert_eq!(c.pictures.iter().map(|p| p.id).collect::<Vec<_>>(), [FIRST_ID], "{:?}", c.attachments);
    let object = mailcraft_model::rich::OBJECT;
    assert_eq!(c.body.text().text(), format!("{FIRST_ID} before{object} after"));
    let m = saved(&mut s);
    let html = m.body.html.as_deref().unwrap();
    let (text, img) = (html.find(" before").unwrap(), html.find("<img").unwrap());
    assert!(text < img, "{html}");
}

/// A picture another program put inside a link comes back in the text with its link (#2775), read
/// in place as any of its pictures is, and the saved draft writes it inside that link again under
/// a Content-ID of this program's.
#[test]
fn a_link_on_another_programs_picture_comes_back_with_it() {
    const CHART: &str = "https://lumen.example/chart";
    let mut s = session();
    let html = format!("<div>See the chart<a href=\"{CHART}\"><img src=\"cid:{OUTLOOK_CID}\" alt=\"Chart\"></a></div>");
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, vec![inline(OUTLOOK_CID, "image001.png", png(16, 7))]);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s);
    assert_eq!(c.pictures.len(), 1, "{:?}", c.attachments);
    let text = c.body.text();
    let picture = text.paragraphs().iter().flat_map(|p| &p.runs).find(|r| r.picture.is_some());
    assert_eq!(picture.and_then(|r| r.style.link.as_deref()), Some(CHART));
    let html = saved(&mut s).body.html.unwrap_or_default();
    assert!(html.contains(&format!("<a href=\"{CHART}\"><img src=\"cid:pic-")), "{html}");
}

#[test]
fn pictures_omitted_from_the_draft_text_do_not_use_its_picture_slots() {
    let tiny = format!("pic-{FIRST_ID}.x");
    let visible = format!("pic-{}.x", FIRST_ID + 1);
    let mut html = format!("<img src='cid:{tiny}' width='1'><span style='display:table-cell' hidden><td>");
    let mut parts = vec![inline(&tiny, "dot.png", png(8, 1)), inline(&visible, "visible.png", png(8, 2))];
    let cap = mailcraft_model::pictures::MAX_PICTURES;
    for index in 1..cap {
        let cid = format!("hidden-{index}@example.org");
        html.push_str(&format!("<img src='cid:{cid}'>"));
        parts.push(inline(&cid, "hidden.png", png(8, 3)));
    }
    html.push_str(&format!("</td></table></span><img src='cid:{visible}'>"));
    let (c, before, after) = opened_and_saved(&html, parts);
    assert_eq!(c.body.text().pictures(), vec![FIRST_ID, FIRST_ID + 1]);
    assert_eq!(c.attachments.len(), cap - 1);
    assert_eq!(after, before);
}

#[test]
fn a_large_duplicate_past_the_input_cutoff_does_not_hide_a_tiny_picture() {
    let cid = format!("pic-{FIRST_ID}.x");
    let other = format!("pic-{}.x", FIRST_ID + 1);
    let start = format!("<img src='cid:{cid}' width='1'><img src='cid:{other}'><!--");
    // Discovery budgets seven bytes for each mark. The two full-size copies need
    // thirteen each with their real ids, so the latter is beyond the final read.
    let start_tags = start.find("<!--").unwrap();
    let padding = mailcraft_html::MAX_INPUT - "<html><body>".len() - (start.len() - start_tags) - "-->".len() - 22;
    let html = format!("{start}{}--><img src='cid:{cid}' width='120'>", "x".repeat(padding));
    let parts = vec![inline(&cid, "dot.png", png(8, 1)), inline(&other, "other.png", png(8, 2))];
    let (c, before, after) = opened_and_saved(&html, parts);
    assert_eq!(c.body.text().pictures(), vec![FIRST_ID, FIRST_ID + 1]);
    assert_eq!(c.pictures[0].width, Some(1));
    assert_eq!(after, before);
}

#[test]
fn plain_text_sends_keep_pictures_from_other_clients_as_files() {
    let html = format!("<p>See the chart<img src=\"cid:{OUTLOOK_CID}\" alt=\"Chart\"></p>");
    let picture = png(40, 7);
    for (kind, command, reopen) in
        [(FolderKind::Drafts, "mail.editDraft", false), (FolderKind::Sent, "mail.resend", false), (FolderKind::Drafts, "mail.editDraft", true)]
    {
        let mut s = session();
        let id = written_elsewhere(&mut s, kind, &html, vec![inline(OUTLOOK_CID, "image001.png", picture.clone())]);
        run(&mut s, command, json!({"id": id}));
        run(&mut s, "compose.formatPlain", json!({}));
        if reopen {
            let draft = saved(&mut s);
            run(&mut s, "compose.close", json!({}));
            run(&mut s, "mail.editDraft", json!({"id": draft.id}));
        }
        let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
        let sent = s.mailbox.message(id).unwrap();
        let wire = mailcraft_mime_model::write(sent, &mailcraft_mime_model::WriteOptions::default());
        let back = mailcraft_mime_model::parse(&wire);
        assert!(back.body.html.is_none(), "{command}, reopen={reopen}");
        assert_eq!(parts_of(&back), vec![picture.clone()], "{command}, reopen={reopen}");
        assert_eq!(back.attachments[0].name, "image001.png");
        assert!(!back.attachments[0].inline);
        assert_eq!(back.body.text.trim_end(), "See the chart");
    }
}

/// Another mail program may write a Content-ID starting with `pic-` and a small number below
/// `FIRST_ID` (such as `pic-1.png@example.org`). It belongs to that program, so the picture stays
/// inline in the text and goes out under a Content-ID of MailCraft's own.
#[test]
fn a_picture_from_another_program_with_a_pic_id_below_first_id_stays_in_the_text() {
    let mut s = session();
    let cid = "pic-1.png@example.org";
    let picture = png(40, 7);
    let html = format!("<p>See the chart<img src=\"cid:{cid}\" alt=\"Chart\" width=\"120\"></p>");
    let id = written_elsewhere(&mut s, FolderKind::Drafts, &html, vec![inline(cid, "pic-1.png", picture.clone())]);
    run(&mut s, "mail.editDraft", json!({"id": id}));
    let c = compose(&s);
    assert_eq!(c.pictures.len(), 1, "{:?}", c.attachments);
    assert!(c.pictures[0].id >= FIRST_ID, "{}", c.pictures[0].id);
    assert_eq!(c.pictures[0].data.as_slice(), picture.as_slice());
    assert_eq!(c.body.text().pictures(), vec![c.pictures[0].id]);
    assert!(c.attachments.is_empty(), "{:?}", c.attachments);

    let saved = saved(&mut s);
    let parts: Vec<&Attachment> = saved.attachments.iter().collect();
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert!(parts[0].content_id.starts_with("pic-") && parts[0].content_id != cid, "{parts:?}");
    let html = saved.body.html.as_deref().unwrap_or_default();
    assert!(html.contains(&format!("cid:{}", parts[0].content_id)) && !html.contains(cid), "{html}");
}

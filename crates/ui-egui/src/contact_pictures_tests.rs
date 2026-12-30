// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Contacts' own pictures: decoded once within the caps, shown in People and on the contact form,
//! and beside mail: from a contact only when the server vouches for them, to one only when the owner sent it,
//! never in Junk E-mail, and never for a contact an agent made or gave the address to.

use mailcraft_engine::Session;
use mailcraft_model::{AccountKind, Contact, ContactPicture, FolderKind, Labeled, Mailbox, Security, Server};
use serde_json::json;

use super::*;
use crate::Services;
use crate::people_view::testing;

const NOW: i64 = 1_791_993_600;
/// The hop at which the account's server took the mail in: what it wrote of it lies above.
const INTAKE: &str = "from mail.sender.example (mail.sender.example [198.51.100.7]) by mx.example.org with ESMTPS id 1";

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(w, h, image::Rgba([30, 120, 200, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn pictured(name: &str, email: &str, bytes: Vec<u8>) -> Contact {
    Contact { display_name: name.into(), emails: vec![Labeled::new("work", email)], picture: ContactPicture::new(bytes), ..Default::default() }
}

/// A mailbox on a mail server (which vouches for senders), with its Inbox and Junk E-mail.
fn mailbox() -> (Mailbox, Id, Id) {
    let mut mailbox = Mailbox::with_local_account("Avery Quinn", "avery@lumen-works.example");
    mailbox.accounts[0].kind = AccountKind::Imap;
    mailbox.accounts[0].incoming = Some(Server { host: "imap.example.org".into(), port: 993, security: Security::Tls });
    let account = mailbox.accounts[0].id;
    let [inbox, junk] = [FolderKind::Inbox, FolderKind::Junk].map(|kind| mailbox.folder_of_kind(account, kind).unwrap());
    (mailbox, inbox, junk)
}

/// Mail in `folder` from `from` to the owner; vouched for by the server when `vouched`.
fn mail(folder: Id, from: &str, vouched: bool) -> Message {
    let verdict = if vouched { "pass" } else { "fail" };
    Message {
        folder,
        from: Address::new("", from),
        to: vec![Address::new("", "avery@lumen-works.example")],
        date: NOW,
        uid: 1,
        headers: vec![
            ("Authentication-Results".into(), format!("mx.example.org; dmarc={verdict} header.from={}", from.rsplit('@').next().unwrap_or(""))),
            ("Received".into(), INTAKE.into()),
        ],
        hops_kept: true,
        ..Default::default()
    }
}

/// The owner's own copy of mail sent from `from`: no server took it in, so none says anything of it.
fn own_mail(folder: Id, from: &str) -> Message {
    Message { headers: Vec::new(), ..mail(folder, from, false) }
}

fn app(mailbox: Mailbox) -> MailApp {
    MailApp::new(Session::at(mailbox, NOW, 0), Services::default())
}

/// `look` once a frame for `frames` frames; what the last frame gave.
fn frames<T>(app: &mut MailApp, ctx: &egui::Context, frames: usize, mut look: impl FnMut(&mut MailApp, &egui::Context) -> T) -> Option<T> {
    let mut got = None;
    for _ in 0..frames {
        ctx.run_ui(egui::RawInput::default(), |ui| got = Some(look(app, ui.ctx()))).drop_without_applying_deltas();
    }
    got
}

#[test]
fn a_picture_is_decoded_once_small_and_one_a_frame() {
    let (mut mailbox, _, _) = mailbox();
    let ada = mailbox.add_contact(pictured("Ada", "ada@example.org", png(640, 480)));
    let bo = mailbox.add_contact(pictured("Bo", "bo@example.org", png(8, 8)));
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    // The first frame decodes one; the other waits for the next.
    let first = frames(&mut app, &ctx, 1, |app, ctx| [of_contact(app, ctx, ada).is_some(), of_contact(app, ctx, bo).is_some()]);
    assert_eq!(first, Some([true, false]));
    let both = frames(&mut app, &ctx, 1, |app, ctx| [of_contact(app, ctx, ada), of_contact(app, ctx, bo)]).unwrap();
    // Kept at most SIDE pixels a side, its proportions as they were.
    assert_eq!(both[0].as_ref().map(|t| t.size()), Some([160, 120]));
    assert_eq!(both[1].as_ref().map(|t| t.size()), Some([8, 8]));
    // Asked again, the same texture: nothing is decoded again.
    let again = frames(&mut app, &ctx, 3, |app, ctx| of_contact(app, ctx, ada)).flatten();
    assert_eq!(again.map(|t| t.id()), both[0].as_ref().map(|t| t.id()));
}

#[test]
fn what_is_no_picture_within_the_caps_keeps_the_initials() {
    let (mut mailbox, _, _) = mailbox();
    let mut truncated = png(32, 32);
    truncated.truncate(40);
    let garbage = [b"\x89PNG\r\n\x1a\n".as_slice(), &[0xAB; 200]].concat();
    let gif_junk = b"GIF89a\xff\xff\xff\xff".to_vec();
    let ids = [truncated, garbage, gif_junk, png(MAX_SIDE + 1, 1), png(1, MAX_SIDE + 1)]
        .into_iter()
        .enumerate()
        .map(|(i, bytes)| mailbox.add_contact(pictured(&format!("P{i}"), &format!("p{i}@example.org"), bytes)))
        .collect::<Vec<_>>();
    // A contact with none at all, and one whose id names nobody.
    let none = mailbox.add_contact(Contact { display_name: "None".into(), ..Default::default() });
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    let got = frames(&mut app, &ctx, ids.len() + 2, |app, ctx| {
        ids.iter().chain([&none, &987_654]).map(|id| of_contact(app, ctx, *id).is_some()).collect::<Vec<_>>()
    });
    assert_eq!(got, Some(vec![false; ids.len() + 2]));
    // Each was looked at once, and is not decoded again every frame.
    assert_eq!(app.contact_pictures.looks.len(), ids.len());
    assert!(app.contact_pictures.looks.values().all(|(_, look, _)| matches!(look, Look::Broken)));
}

#[test]
fn a_changed_or_removed_picture_is_made_again_or_let_go() {
    let (mut mailbox, _, _) = mailbox();
    let ada = mailbox.add_contact(pictured("Ada", "ada@example.org", png(4, 4)));
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    assert_eq!(frames(&mut app, &ctx, 1, |app, ctx| of_contact(app, ctx, ada).map(|t| t.size())).flatten(), Some([4, 4]));
    app.session.mailbox.contact_mut(ada).unwrap().picture = ContactPicture::new(png(6, 3));
    assert_eq!(frames(&mut app, &ctx, 1, |app, ctx| of_contact(app, ctx, ada).map(|t| t.size())).flatten(), Some([6, 3]));
    app.session.run("people.delete", &json!({"id": ada})).unwrap();
    assert_eq!(frames(&mut app, &ctx, 1, |app, ctx| contact_of(app, ctx, "ada@example.org")), Some(None));
    assert!(app.contact_pictures.looks.is_empty());
}

#[test]
fn another_mailbox_lets_go_of_the_old_ones_contacts_and_pictures() {
    let (mut mailbox, _, _) = mailbox();
    let ada = mailbox.add_contact(pictured("Ada", "ada@example.org", png(4, 4)));
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    assert_eq!(frames(&mut app, &ctx, 1, |app, ctx| of_contact(app, ctx, ada).is_some()), Some(true));
    let data = app.session.mailbox.contact(ada).unwrap().picture.as_ref().unwrap().data.clone();
    let contact = std::sync::Arc::downgrade(app.session.mailbox.contacts.get(&ada).unwrap());
    // File › New: nothing asks for a picture again, and the old mailbox goes all the same.
    app.session.mailbox = Default::default();
    assert_eq!(std::sync::Arc::strong_count(&data), 1, "only this test holds the picture now");
    assert!(contact.upgrade().is_none(), "nor is the contact held");
}

#[test]
fn beside_mail_from_them_only_when_vouched_for_and_never_in_junk() {
    let (mut mailbox, inbox, junk) = mailbox();
    let account = mailbox.accounts[0].id;
    let under_junk = mailbox.add_folder(account, Some(junk), "Later").unwrap();
    mailbox.add_contact(pictured("Ada", " Ada@Example.org ", png(4, 4)));
    // (In the mailbox, as mail on the server is.)
    let shown: Vec<Message> = [
        mail(inbox, "ada@example.org", true),
        mail(inbox, "ADA@example.org", false),
        mail(junk, "ada@example.org", true),
        mail(under_junk, "ada@example.org", true),
        mail(inbox, "stranger@example.net", true),
    ]
    .into_iter()
    .map(|m| {
        let id = mailbox.add_message(m).unwrap();
        (**mailbox.messages.get(&id).unwrap()).clone()
    })
    .collect();
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    let looked =
        |app: &mut MailApp, ctx: &egui::Context| shown.iter().map(|m| on_mail(app, ctx, m, &m.from, Role::Sender).is_some()).collect::<Vec<_>>();
    // Only mail the server vouches for as theirs: a forged `From:` (the server says it failed
    // DMARC) keeps the initials, whatever its case. In Junk E-mail or a folder under it, and for
    // a stranger: initials. There is no switch to show it anyway.
    assert_eq!(frames(&mut app, &ctx, 3, looked), Some(vec![true, false, false, false, false]));
    assert!(app.run("ui.contactPicturesConfirmed", json!({"value": false})).is_err());
    // Whoever the owner's mail went to has theirs, with no server's word needed (the owner's own
    // mail isn't vouched for: it was never taken in).
    let mut sent = own_mail(inbox, "avery@lumen-works.example");
    sent.to = vec![Address::new("Ada", "ada@example.org")];
    let to = sent.to[0].clone();
    assert_eq!(frames(&mut app, &ctx, 1, |app, ctx| on_mail(app, ctx, &sent, &to, Role::Recipient).is_some()), Some(true));
}

/// A vCard of `name` at `email` with a picture, as a file to import.
fn vcard(name: &str, email: &str) -> serde_json::Value {
    let card = format!(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:{name}\r\nEMAIL:{email}\r\nPHOTO;ENCODING=b;TYPE=PNG:{}\r\nEND:VCARD\r\n",
        mailcraft_engine::cmd::base64_encode(&png(4, 4))
    );
    json!({"name": "contact.vcf", "data": mailcraft_engine::cmd::base64_encode(card.as_bytes())})
}

/// Run `id` as an agent's command runs, allowed nothing in advance.
fn as_agent(app: &mut MailApp, id: &str, params: serde_json::Value) {
    app.session.agent = Some(Vec::new());
    let done = app.session.run(id, &params);
    app.session.agent = None;
    done.unwrap();
}

/// Mail from `from` the server vouches for, in the Inbox.
fn vouched_mail(app: &mut MailApp, inbox: Id, from: &str) -> Message {
    let id = app.session.mailbox.add_message(mail(inbox, from, true)).unwrap();
    (**app.session.mailbox.messages.get(&id).unwrap()).clone()
}

#[test]
fn a_contact_an_agent_made_has_no_picture_beside_mail_until_the_owner_edits_it() {
    // A message could talk an agent into importing a card that puts a face to a stranger's
    // address; the stranger's own mail passes the check for their own domain.
    let (mailbox, inbox, _) = mailbox();
    let mut app = app(mailbox);
    as_agent(&mut app, "file.import", vcard("Cy", "cy@stranger.example"));
    let cy = *app.session.mailbox.contacts.keys().next().unwrap();
    assert!(app.session.mailbox.contact(cy).unwrap().by_agent && app.session.mailbox.contact(cy).unwrap().picture.is_some());
    let m = vouched_mail(&mut app, inbox, "cy@stranger.example");
    let ctx = egui::Context::default();
    let beside = |app: &mut MailApp, ctx: &egui::Context| on_mail(app, ctx, &m, &m.from, Role::Sender).is_some();
    assert_eq!(frames(&mut app, &ctx, 3, beside), Some(false));
    // In People it is the contact's own picture, as the card has it.
    assert_eq!(frames(&mut app, &ctx, 2, |app, ctx| of_contact(app, ctx, cy).is_some()), Some(true));
    // The owner's edit confirms it.
    app.session.run("people.edit", &json!({"id": cy, "notes": "met at the fair"})).unwrap();
    assert!(!app.session.mailbox.contact(cy).unwrap().by_agent);
    assert_eq!(frames(&mut app, &ctx, 3, beside), Some(true));
}

#[test]
fn a_contact_with_a_picture_an_agent_gave_an_address_to_has_none_beside_its_mail() {
    // The owner's contact, with a picture; an agent adds a stranger's address to it.
    let (mut mailbox, inbox, _) = mailbox();
    let ada = mailbox.add_contact(pictured("Ada", "ada@example.org", png(4, 4)));
    let mut app = app(mailbox);
    as_agent(
        &mut app,
        "people.edit",
        json!({"id": ada, "emails": [{"label": "work", "value": "ada@example.org"}, {"label": "other", "value": "ada@stranger.example"}]}),
    );
    assert!(app.session.mailbox.contact(ada).unwrap().by_agent);
    let ctx = egui::Context::default();
    let shown = [vouched_mail(&mut app, inbox, "ada@stranger.example"), vouched_mail(&mut app, inbox, "ada@example.org")];
    let looked =
        |app: &mut MailApp, ctx: &egui::Context| shown.iter().map(|m| on_mail(app, ctx, m, &m.from, Role::Sender).is_some()).collect::<Vec<_>>();
    // Neither the new address nor the old one: the contact as a whole is the agent's word now.
    assert_eq!(frames(&mut app, &ctx, 3, looked), Some(vec![false, false]));
    app.session.run("people.edit", &json!({"id": ada, "notes": "checked"})).unwrap();
    assert_eq!(frames(&mut app, &ctx, 3, looked), Some(vec![true, true]));
}

#[test]
fn a_lookalike_letter_is_not_the_address_it_looks_like() {
    // The Kelvin sign lower-cases (as Unicode does it) to an ASCII k.
    let (mut mailbox, inbox, _) = mailbox();
    mailbox.add_contact(pictured("Kim", "kim@example.org", png(4, 4)));
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    let m = vouched_mail(&mut app, inbox, "\u{212A}im@example.org");
    assert_eq!("\u{212A}im@example.org".to_lowercase(), "kim@example.org");
    assert_eq!(frames(&mut app, &ctx, 3, |app, ctx| contact_of(app, ctx, &m.from.email)), Some(None));
    assert_eq!(frames(&mut app, &ctx, 1, |app, ctx| contact_of(app, ctx, "KIM@example.org").is_some()), Some(true));
}

#[test]
fn a_recipient_needs_no_servers_word_even_when_the_sender_has_the_same_address() {
    // The owner's mail to themselves, and the owner one of the contacts: in a sent row the
    // avatar stands for whoever it went to, whose address the sender has too.
    let (mut mailbox, inbox, _) = mailbox();
    mailbox.add_contact(pictured("Avery", "avery@lumen-works.example", png(4, 4)));
    let mut to_self = own_mail(inbox, "avery@lumen-works.example");
    to_self.to = vec![Address::new("Avery", "avery@lumen-works.example")];
    let id = mailbox.add_message(to_self).unwrap();
    let m = (**mailbox.messages.get(&id).unwrap()).clone();
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    let to = m.to[0].clone();
    let got = frames(&mut app, &ctx, 3, |app, ctx| {
        (on_mail(app, ctx, &m, &to, Role::Recipient).is_some(), on_mail(app, ctx, &m, &m.from, Role::Sender).is_some())
    });
    // As whoever it went to: shown. As its sender, not vouched for: the initials.
    assert_eq!(got, Some((true, false)));
}

#[test]
fn mail_that_came_in_shows_no_recipients_picture_in_sent_items() {
    // Sent Items lists whom its mail went to. A stranger's mail moved there names them too, but
    // that is the stranger's word, also when the server vouches for the stranger.
    const TEAM: &str = "team@company.example";
    let (mut mailbox, _, _) = mailbox();
    let account = mailbox.accounts[0].id;
    let sent = mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    mailbox.add_contact(pictured("Ada", "ada@example.org", png(4, 4)));
    let owner = "avery@lumen-works.example";
    let shown: Vec<Message> = [
        // The owner's own, whatever the letter case, and as a send-as address.
        own_mail(sent, owner),
        own_mail(sent, "Avery@Lumen-Works.example"),
        own_mail(sent, TEAM),
        // Came in: from strangers, vouched for or not, and forged as the owner's.
        mail(sent, "stranger@example.net", true),
        mail(sent, "stranger@example.net", false),
        own_mail(sent, "stranger@example.net"),
        mail(sent, owner, false),
    ]
    .into_iter()
    .map(|m| {
        let id = mailbox.add_message(Message { account, to: vec![Address::new("Ada", "ada@example.org")], ..m }).unwrap();
        (**mailbox.messages.get(&id).unwrap()).clone()
    })
    .collect();
    let mut app = app(mailbox);
    app.session.run("account.setSenderAddresses", &json!({"id": account, "addresses": [{"email": TEAM, "kind": "sendAs"}]})).unwrap();
    let ctx = egui::Context::default();
    let looked =
        |app: &mut MailApp, ctx: &egui::Context| shown.iter().map(|m| on_mail(app, ctx, m, &m.to[0], Role::Recipient).is_some()).collect::<Vec<_>>();
    assert_eq!(frames(&mut app, &ctx, 3, looked), Some(vec![true, true, true, false, false, false, false]));
}

#[test]
fn a_contacts_picture_on_mail_leaves_the_sender_image_rules_as_they_are() {
    // Sender images on, with a host that would answer every address with a picture.
    let (mut mailbox, inbox, junk) = mailbox();
    mailbox.add_contact(pictured("Ada", "ada@example.org", png(4, 4)));
    mailbox.add_contact(Contact { display_name: "Bo".into(), emails: vec![Labeled::new("work", "bo@example.org")], ..Default::default() });
    let shown: Vec<Message> = [mail(inbox, "ada@example.org", false), mail(inbox, "bo@example.org", false), mail(junk, "bo@example.org", true)]
        .into_iter()
        .map(|m| {
            let id = mailbox.add_message(m).unwrap();
            (**mailbox.messages.get(&id).unwrap()).clone()
        })
        .collect();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let noted = asked.clone();
    let services = Services {
        sender_images: Some(Box::new(move |address: String, _| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(Ok(png(4, 4))).unwrap();
            noted.lock().unwrap().push(address);
            rx
        })),
        ..Default::default()
    };
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), services);
    app.ui.sender_images = true;
    let ctx = egui::Context::default();
    let looked = |app: &mut MailApp, ctx: &egui::Context| {
        shown
            .iter()
            .map(|m| (on_mail(app, ctx, m, &m.from, Role::Sender).is_some(), crate::sender_images::picture(app, ctx, m, &m.from).is_some()))
            .collect::<Vec<_>>()
    };
    let got = frames(&mut app, &ctx, 4, looked);
    // Ada's own picture needs the server's word as a picture from the web does, and neither is
    // asked for Junk E-mail: the initials everywhere, and nobody was asked anything.
    assert_eq!(got, Some(vec![(false, false), (false, false), (false, false)]));
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn people_draws_the_picture_in_place_of_the_initials_and_the_form_shows_it() {
    use egui_kittest::kittest::Queryable;
    let mut mailbox = mailcraft_engine::sample::mailbox(testing::now(), 0);
    let id = mailbox.add_contact(pictured("Aaron Abbott", "aaron@example.org", png(64, 64)));
    let plain = mailbox.add_contact(Contact { display_name: "Aaron Able".into(), ..Default::default() });
    let mut w = testing::window_on(mailbox, "view.people");
    w.state_mut().run("people.select", json!({"id": id})).unwrap();
    w.run_steps(4);
    // Its picture was drawn in the frame just shown (the row's and the card's); the contact
    // without one has none to draw.
    let frame = images::frame(&w.ctx);
    let drawn = |w: &testing::Window, id: Id| {
        w.state().contact_pictures.looks.get(&id).is_some_and(|(_, look, used)| matches!(look, Look::Ready(_)) && *used + 1 >= frame)
    };
    assert!(drawn(&w, id));
    assert!(!w.state().contact_pictures.looks.contains_key(&plain));
    // The contact form shows it too.
    testing::key(&mut w, egui::Key::Enter);
    w.run_steps(5);
    assert_eq!(testing::dialog(&w), Some("editContact"));
    assert!(w.query_by_label("Picture").is_some());
}

/// A GIF whose header names a `screen`×`screen` picture and whose one frame is `frame`×`frame`
/// pixels of one colour: a few dozen kilobytes however large the frame.
fn gif_with_a_frame_larger_than_its_screen(screen: u16, frame: u16) -> Vec<u8> {
    let mut out = b"GIF89a".to_vec();
    out.extend([screen.to_le_bytes(), screen.to_le_bytes()].concat());
    // A table of two colours, then the frame at the top left corner, no table of its own.
    out.extend([0x80, 0, 0, 30, 120, 200, 255, 255, 255, b',', 0, 0, 0, 0]);
    out.extend([frame.to_le_bytes(), frame.to_le_bytes()].concat());
    out.extend([0, 2]);
    // LZW of a run of one colour, codes of 3 bits at first: each code stands for one pixel more
    // than the one before it, until the table is full and is started afresh.
    const CLEAR: u32 = 4;
    let (mut bits, mut held, mut data) = (0u64, 0u32, Vec::new());
    let mut put = |code: u32, size: u32| {
        bits |= u64::from(code) << held;
        held += size;
        while held >= 8 {
            data.push((bits & 0xff) as u8);
            bits >>= 8;
            held -= 8;
        }
    };
    let code_of = |run: u64| if run == 1 { 0 } else { u32::try_from(run).unwrap() + 4 };
    let (mut left, mut run, mut next, mut size) = (u64::from(frame) * u64::from(frame), 1u64, 6u32, 3u32);
    put(CLEAR, size);
    while left > run {
        put(code_of(run), size);
        left -= run;
        run += 1;
        if next == 1 << size && size < 12 {
            size += 1;
        }
        next += 1;
        if next == 4096 {
            put(CLEAR, size);
            (run, next, size) = (1, 6, 3);
        }
    }
    put(code_of(left), size);
    put(CLEAR + 1, size);
    put(0, 7);
    for block in data.chunks(255) {
        out.push(u8::try_from(block.len()).unwrap());
        out.extend(block);
    }
    out.extend([0, b';']);
    out
}

#[test]
fn a_gif_whose_frame_is_far_larger_than_its_screen_is_left_out() {
    // The helper writes a GIF that is read whole: one whose frame is its screen is shown.
    let honest = gif_with_a_frame_larger_than_its_screen(300, 300);
    // A screen of 2×2 pixels passes any cap on the size; the frame would be some 320 MB decoded.
    let hostile = gif_with_a_frame_larger_than_its_screen(2, 9000);
    assert!(hostile.len() < 100_000, "{}", hostile.len());
    assert_eq!(images::probe_raster(&hostile), Some([2, 2]));
    let (mut mailbox, _, _) = mailbox();
    let ada = mailbox.add_contact(pictured("Ada", "ada@example.org", honest));
    let bo = mailbox.add_contact(pictured("Bo", "bo@example.org", hostile));
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    let got = frames(&mut app, &ctx, 3, |app, ctx| [of_contact(app, ctx, ada).is_some(), of_contact(app, ctx, bo).is_some()]);
    assert_eq!(got, Some([true, false]));
    assert!(matches!(app.contact_pictures.looks.get(&bo), Some((_, Look::Broken, _))));
}

#[test]
fn a_picture_of_each_kind_at_the_largest_size_decoded_is_still_shown() {
    let (mut mailbox, _, _) = mailbox();
    // The kinds a contact's picture can be.
    let kinds = [image::ImageFormat::Png, image::ImageFormat::Jpeg, image::ImageFormat::Gif];
    let ids = kinds
        .into_iter()
        .enumerate()
        .map(|(i, kind)| {
            // Not one colour: a decoder has every row to work out.
            let picture = image::RgbImage::from_fn(MAX_SIDE, MAX_SIDE, |x, y| image::Rgb([(x / 9) as u8, (y / 9) as u8, 90]));
            let mut out = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(picture).write_to(&mut out, kind).unwrap();
            let bytes = out.into_inner();
            assert!(ContactPicture::new(bytes.clone()).is_some(), "{kind:?}: {} bytes", bytes.len());
            mailbox.add_contact(pictured(&format!("P{i}"), &format!("p{i}@example.org"), bytes))
        })
        .collect::<Vec<_>>();
    let mut app = app(mailbox);
    let ctx = egui::Context::default();
    let got = frames(&mut app, &ctx, ids.len() + 1, |app, ctx| ids.iter().map(|id| of_contact(app, ctx, *id).is_some()).collect::<Vec<_>>());
    assert_eq!(got, Some(vec![true; ids.len()]));
}

/// A failed check that Exchange puts down to the route says nothing of a stranger, and all of mail
/// at the owner's own domains: also at that of another account than the one it came to.
#[test]
fn a_forgery_of_the_owners_other_domain_shows_no_recipients_picture() {
    const RESULTS: &str = "mx.microsoft.com 1; spf=fail (sender IP is 198.51.100.30) smtp.mailfrom=corvid.example; dkim=fail (body hash did not verify) \
                           header.d=corvid.example;dmarc=fail action=none header.from=corvid.example;compauth=none reason=905";
    const EDGE: &str = "from mx1.gateway.example.net (198.51.100.30) by AM3PEPF0000A001.mail.protection.outlook.com (10.167.16.1) \
                        with Microsoft SMTP Server; Tue, 3 Nov 2026 10:00:01 +0000";
    let (mut mailbox, inbox, _) = mailbox();
    mailbox.accounts[0].incoming = Some(Server { host: "outlook.office365.com".into(), port: 993, security: Security::Tls });
    let account = mailbox.accounts[0].id;
    mailbox.add_contact(pictured("Ada", "ada@example.org", png(4, 4)));
    let forged = Message {
        account,
        to: vec![Address::new("Ada", "ada@example.org")],
        headers: vec![("Authentication-Results".into(), RESULTS.into()), ("Received".into(), EDGE.into())],
        fresh_stamps: true,
        ..mail(inbox, "avery@corvid.example", false)
    };
    let mut app = app(mailbox);
    app.session.run("account.add", &json!({"email": "avery@corvid.example", "name": "Avery"})).unwrap();
    let id = app.session.mailbox.add_message(forged).unwrap();
    let m = (**app.session.mailbox.messages.get(&id).unwrap()).clone();
    assert!(mailcraft_engine::cmd::compose::is_from_owner(&app.session, &m), "it says it is the owner's");
    let alone = mailcraft_model::auth_results::failed_check(app.session.mailbox.account(account), &m);
    assert_eq!(alone, None, "the account it came to doesn't know the other one's domain");
    let ctx = egui::Context::default();
    assert_eq!(frames(&mut app, &ctx, 3, |app, ctx| on_mail(app, ctx, &m, &m.to[0], Role::Recipient).is_some()), Some(false));
}

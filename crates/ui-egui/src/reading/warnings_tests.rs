// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sender warnings in the window (#508): the banner and its colour, the External tag, the mark
//! on a row, the mark on a link.
//!
//! The people, hosts and addresses are invented.

use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::Session;
use mailcraft_model::sync::{FolderDelta, SyncResult};
use mailcraft_model::{Address, Body, FolderKind, Message};
use serde_json::json;

use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Window = egui_kittest::Harness<'static, MailApp>;

/// A sender's address of 73 characters, its domain at the end (#2842).
const LONG: &str = "pay.example.billing-department.account-security.verification@evil.example";

fn mail(name: &str, email: &str, subject: &str, results: Option<&str>, html: Option<&str>) -> Message {
    Message {
        from: Address::new(name, email),
        subject: subject.into(),
        message_id: format!("{}@example.org", subject.replace(' ', ".")),
        date: NOW - 3_600,
        headers: results.map(|r| vec![("Authentication-Results".to_string(), r.to_string())]).unwrap_or_default(),
        body: Body { text: "Hello.".into(), html: html.map(str::to_string) },
        ..Default::default()
    }
}

/// Avery's window on an IMAP account at Lumen, with Maya at Lumen and Lin at Harbor Works as
/// contacts, and the Inbox holding a message for each warning.
fn window() -> Window {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), NOW, 0);
    let a = s
        .run("account.add", &json!({"email": "avery@lumen.example", "displayName": "Avery Quinn", "incoming": {"host": "imap.lumen.example"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    for (name, email) in [("Maya Okafor", "maya@lumen.example"), ("Lin Zhao", "lin.zhao@harborworks.example")] {
        s.run("people.new", &json!({"displayName": name, "email": email})).unwrap();
    }
    let new = vec![
        mail("Cloudline Billing", "billing@cloudline.example", "Failed", Some("mx.lumen.example; dmarc=fail header.from=cloudline.example"), None),
        mail("Maya Okafor", "maya.okafor@freemail.example", "Hidden", None, None),
        mail("Lin", "lin@harborwork.example", "Lookalike", None, None),
        mail(
            "Lin Zhao",
            "lin.zhao@harborworks.example",
            "Link",
            None,
            Some("<p>Track it at <a href=\"https://parcel-track.example/x\">harborworks.example/track</a>.</p>"),
        ),
        mail("Lin Zhao", "lin.zhao@harborworks.example", "Plain", None, None),
        mail("Maya Okafor", "maya@lumen.example", "Colleague", None, None),
        // A name that is another address, over an address longer than a name is shown (#2842).
        mail("billing@pay.example", LONG, "Long", None, None),
    ];
    let new = new.into_iter().enumerate().map(|(i, m)| Message { uid: i as u32 + 1, ..m }).collect();
    let result = SyncResult {
        account: a,
        folders: vec![FolderDelta {
            id: None,
            remote: "INBOX".into(),
            kind: FolderKind::Inbox,
            uid_validity: 7,
            uid_seen: 50,
            new,
            ..Default::default()
        }],
        ..Default::default()
    };
    s.run("sync.apply", &json!({"result": result})).unwrap();
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    s.run("folder.select", &json!({"id": inbox})).unwrap();
    let mut app = MailApp::new(s, Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(3);
    harness
}

fn id(harness: &Window, subject: &str) -> u64 {
    harness.state().session.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap()
}

fn open(harness: &mut Window, subject: &str) -> u64 {
    let id = id(harness, subject);
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(4);
    id
}

fn says(harness: &Window, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

#[test]
fn a_warning_is_a_red_banner_with_its_reason() {
    let mut harness = window();
    let failed = open(&mut harness, "Failed");
    assert!(harness.state().hit.rect("senderWarnings", failed).is_some());
    assert!(says(&harness, "This message may not be what it seems."));
    assert!(says(&harness, "Failed check."));
    // External joins in as a line, beside the reason that brought the banner.
    assert!(says(&harness, "From outside your organisation."));
    assert!(harness.state().hit.rect("externalTag", failed).is_some());

    let hidden = open(&mut harness, "Hidden");
    assert!(harness.state().hit.rect("senderWarnings", hidden).is_some());
    assert!(says(&harness, "The name of someone you know."));
}

#[test]
fn cautions_are_amber_and_external_alone_is_only_a_tag() {
    let mut harness = window();
    open(&mut harness, "Lookalike");
    assert!(says(&harness, "Be careful with this message."));
    assert!(says(&harness, "Lookalike address."));
    assert!(!says(&harness, "This message may not be what it seems."));

    let link = open(&mut harness, "Link");
    assert!(says(&harness, "A link goes somewhere else."));
    assert!(says(&harness, "goes to parcel-track.example"));
    let m = harness.state().session.mailbox.messages.get(&link).unwrap().clone();
    let flagged = super::warnings::mismatched(harness.state_mut(), &m);
    assert_eq!(flagged, ["https://parcel-track.example/x"]);
    assert!(super::warnings::is_mismatched(" https://Parcel-Track.example/x", &flagged));
    assert!(!super::warnings::is_mismatched("https://parcel-track.example/y", &flagged));

    let plain = open(&mut harness, "Plain");
    assert!(harness.state().hit.rect("senderWarnings", plain).is_none());
    assert!(harness.state().hit.rect("externalTag", plain).is_some());

    let colleague = open(&mut harness, "Colleague");
    assert!(harness.state().hit.rect("senderWarnings", colleague).is_none());
    assert!(harness.state().hit.rect("externalTag", colleague).is_none());
}

fn dismiss(harness: &mut Window, label: &str) {
    harness.get_by_label(label).click();
    harness.run_steps(4);
}

#[test]
fn a_caution_is_dismissed_with_its_cross_and_stays_gone() {
    let mut harness = window();
    let odd = open(&mut harness, "Lookalike");
    assert!(harness.state().hit.rect("senderWarnings", odd).is_some());
    dismiss(&mut harness, "Dismiss");
    // The banner is gone, and the message remembers it; the External tag stays.
    assert!(harness.state().hit.rect("senderWarnings", odd).is_none());
    assert!(harness.state().hit.rect("senderWarningsCollapsed", odd).is_none());
    assert!(!says(&harness, "Be careful with this message."));
    assert_eq!(harness.state().session.mailbox.messages.get(&odd).unwrap().warnings_dismissed, ["external", "lookalikeSender"]);
    assert!(harness.state().hit.rect("externalTag", odd).is_some());
    // Another message still has its banner.
    let link = open(&mut harness, "Link");
    assert!(harness.state().hit.rect("senderWarnings", link).is_some());
    // Undo brings it back.
    harness.state_mut().execute("edit.undo", json!({})).unwrap();
    open(&mut harness, "Lookalike");
    assert!(harness.state().hit.rect("senderWarnings", odd).is_some());
}

#[test]
fn a_warning_dismissed_is_a_slim_bar_that_opens_again() {
    let mut harness = window();
    let failed = open(&mut harness, "Failed");
    assert!(says(&harness, "Failed check."));
    dismiss(&mut harness, "Dismiss");
    assert!(harness.state().hit.rect("senderWarnings", failed).is_none());
    let slim = harness.state().hit.rect("senderWarningsCollapsed", failed).expect("the slim bar");
    assert!(slim.height() < 30.0, "{slim:?}");
    assert!(says(&harness, "This message may not be what it seems."));
    assert!(!says(&harness, "Failed check."));
    // A click opens it; its cross hides it again.
    harness.get_by_label("Show this message's warning").click();
    harness.run_steps(4);
    assert!(harness.state().hit.rect("senderWarnings", failed).is_some());
    assert!(says(&harness, "Failed check."));
    dismiss(&mut harness, "Hide");
    assert!(harness.state().hit.rect("senderWarningsCollapsed", failed).is_some());
}

#[test]
fn a_new_kind_of_warning_shows_the_dismissed_banner_again() {
    let mut harness = window();
    let odd = open(&mut harness, "Lookalike");
    dismiss(&mut harness, "Dismiss");
    assert!(harness.state().hit.rect("senderWarnings", odd).is_none());
    harness.state_mut().session.mailbox.message_mut(odd).unwrap().headers =
        vec![("Authentication-Results".into(), "mx.lumen.example; dmarc=fail header.from=harborwork.example".into())];
    harness.run_steps(4);
    assert!(says(&harness, "This message may not be what it seems."));
}

#[test]
fn only_a_failed_check_or_a_hidden_address_marks_the_row() {
    let mut harness = window();
    // The same in the list laid out in columns (#344).
    for columns in [false, true] {
        harness.state_mut().execute("view.columns", json!({"enabled": columns})).unwrap();
        harness.run_steps(2);
        let state = harness.state();
        for (subject, marked) in [("Failed", true), ("Hidden", true), ("Lookalike", false), ("Link", false), ("Plain", false), ("Colleague", false)] {
            let id = id(&harness, subject);
            assert!(state.hit.rect("message", id).is_some(), "{subject} is not on screen");
            assert_eq!(state.hit.rect("messageWarning", id).is_some(), marked, "{subject}, columns {columns}");
        }
    }
}

#[test]
fn what_the_banner_shows_never_turns_round() {
    // A right-to-left override would show `lumen.example` for `lumen.elpmaxe`.
    assert_eq!(super::warnings::short("lumen.\u{202e}elpmaxe"), "lumen.elpmaxe");
    assert_eq!(super::warnings::short("\u{2067}Maya\u{2069} \u{200f}Okafor\u{061c}"), "Maya Okafor");
    // (#454) As names are shown: one line, without a zero-width space, cut where a letter ends.
    assert_eq!(super::warnings::short("Maya\n\u{200b}Okafor"), "Maya Okafor");
    assert_eq!(super::warnings::short(&"M".repeat(100)).chars().count(), 60);
}

#[test]
fn the_banner_shows_a_long_address_whole_with_its_domain() {
    // The real address was cut at 60 characters, and its domain went with the cut (#2842).
    let mut harness = window();
    let long = open(&mut harness, "Long");
    assert!(harness.state().hit.rect("senderWarnings", long).is_some());
    assert!(says(&harness, "The name hides another address."));
    assert!(says(&harness, &format!("but the message came from {LONG}.")));
}

#[test]
fn an_address_keeps_its_end_and_a_name_its_start() {
    use super::warnings::{short, short_address, whole};
    assert_eq!(whole(LONG), LONG);
    assert_eq!(whole("verification@evil.\u{202e}elpmaxe"), "verification@evil.elpmaxe");
    // (#454) Nothing that shows nothing, and an address's spaces as they are.
    assert_eq!(whole(" \"a  b\"@ev\u{200b}il.example\n"), "\"a  b\"@evil.example");
    // Past the longest address there can be, the start goes and the domain stays.
    let made_up = format!("{}@evil.example", "a".repeat(300));
    let shown = whole(&made_up);
    assert_eq!(shown.chars().count(), 254);
    assert!(shown.starts_with('…') && shown.ends_with("aaa@evil.example"));
    // However long: the end is what is shown, never a domain written before it.
    let padded = format!("{}@pay.example{}@evil.example", "a".repeat(65_524), "a".repeat(300));
    assert!(whole(&padded).ends_with("aaa@evil.example") && !whole(&padded).contains("pay.example"));
    // Where a line shares its row with buttons (a signature's), an address is cut at 60 but
    // keeps its domain.
    let cut = short_address(LONG);
    assert_eq!(cut.chars().count(), 60);
    assert!(cut.starts_with('…') && cut.ends_with("verification@evil.example"));
    assert_eq!(short_address("lin@harborworks.example"), "lin@harborworks.example");
    // A name is still cut at 60, keeping its start.
    let name = "B".repeat(80);
    assert_eq!(short(&name), format!("{}…", "B".repeat(59)));
}

/// The picture for the pull request, in both themes, when `MAILCRAFT_SHOTS_DIR` names a folder:
/// the banner over the message from a long address (#2842).
#[test]
fn shots() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let dir = std::path::Path::new(&dir);
    let mut harness = window();
    let long = open(&mut harness, "Long");
    for theme in ["light", "dark"] {
        harness.state_mut().execute("ui.theme", json!({"value": theme})).unwrap();
        harness.run_steps(4);
        let banner = harness.state().hit.rect("senderWarnings", long).unwrap().expand(8.0);
        let ppp = harness.ctx.pixels_per_point();
        let full = harness.render().unwrap();
        let (x, y) = ((banner.min.x * ppp).max(0.0) as u32, (banner.min.y * ppp).max(0.0) as u32);
        let (w, h) = ((banner.width() * ppp) as u32, (banner.height() * ppp) as u32);
        image::imageops::crop_imm(&full, x, y, w.min(full.width() - x), h.min(full.height() - y))
            .to_image()
            .save(dir.join(format!("sender-warning-{theme}.png")))
            .unwrap();
    }
}

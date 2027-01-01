// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::sync::Arc;

use mailcraft_engine::Session;
use mailcraft_model::{Attachment, FolderKind, Message};

use crate::Core;
use crate::fake_tests::{FakePlatform, block_on, now};
use crate::links::link_target;
use crate::records::{LinkKind, LinkRules, MessageView};

#[test]
fn only_five_kinds_of_link_are_followed() {
    let kind = |u: &str| link_target(u.to_string(), LinkRules::default()).map(|t| t.kind);
    assert_eq!(kind("https://example.org/a?b=c"), Some(LinkKind::Web));
    assert_eq!(kind("HTTP://Example.ORG/"), Some(LinkKind::Web));
    assert_eq!(kind("mailto:ada@example.org"), Some(LinkKind::Mail));
    assert_eq!(kind("tel:+15550100"), Some(LinkKind::Phone));
    let shown = |u: &str| link_target(u.to_string(), LinkRules::default()).map(|t| t.shown);
    assert_eq!(shown("TeL:+15550100"), Some("tel:+15550100".to_string()));
    assert_eq!(kind("cid:logo"), Some(LinkKind::Part));
    for bad in [
        "",
        "javascript:alert(1)",
        "data:text/html,<b>",
        "file:///etc/passwd",
        "intent://x#Intent;scheme=http;end",
        "ftp://example.org/",
        "example.org/relative",
        "https://",
        "https://exa mple.org/",
        "https://example.org\\@evil.example/",
        "https://ex\u{200b}ample.org/",
        "https://example.org/\u{202e}gpj.exe",
        "http\t://example.org/",
        "https://user@example.org:99999999/",
    ] {
        assert_eq!(kind(bad), None, "{bad:?}");
    }
    assert_eq!(kind(&format!("https://example.org/{}", "a".repeat(70_000))), None);
}

#[test]
fn the_host_shown_is_the_host_reached() {
    let shown = |u: &str| link_target(u.to_string(), LinkRules::default()).map(|t| t.shown).unwrap_or_default();
    assert_eq!(shown("https://EXAMPLE.org/Path"), "https://example.org/Path");
    // A letter from another script shows as Punycode, so that a look-alike is seen for what it is.
    assert!(shown("https://exаmple.org/").contains("xn--"));
}

#[test]
fn the_platform_is_handed_only_web_addresses_and_phone_numbers() {
    use crate::HostError;
    let platform = FakePlatform::new();
    let core = Core::new(platform.clone()).unwrap();
    assert!(core.open_link("https://example.org/a".to_string()).is_ok());
    assert!(core.open_link("tel:+15550100".to_string()).is_ok());
    for refused in
        ["mailto:ada@example.org", "cid:logo", "javascript:alert(1)", "file:///etc/passwd", "intent://x#Intent;scheme=http;end", "", "https://"]
    {
        assert_eq!(core.open_link(refused.to_string()), Err(HostError::Unsupported), "{refused:?}");
    }
    assert_eq!(*platform.opened.lock().unwrap(), vec!["https://example.org/a".to_string(), "tel:+15550100".to_string()]);
}

const WRITTEN: &str = "https://shop.example/offer?id=7&utm_source=letter&fbclid=abc";
const CLEAN: &str = "https://shop.example/offer?id=7";

/// What opens, and what Open Original Link opens.
fn both(url: &str, rules: &LinkRules) -> (String, Option<String>) {
    let t = link_target(url.to_string(), rules.clone()).unwrap();
    (t.shown, t.original)
}

#[test]
fn a_web_link_opens_without_its_tracking_codes_and_keeps_the_address_as_written() {
    let none = LinkRules::default();
    assert_eq!(both(WRITTEN, &none), (CLEAN.to_string(), Some(WRITTEN.to_string())));
    assert_eq!(both(CLEAN, &none), (CLEAN.to_string(), None));
    // Signing in, unsubscribing and MailCraft's own are never touched.
    for left in [
        "https://login.live.com/?utm_source=m",
        "https://shop.example/unsubscribe?utm_source=m",
        "https://mailcraft.work/?utm_source=m",
        "mailto:ada@example.org?subject=utm_source",
    ] {
        assert_eq!(both(left, &none), (left.to_string(), None), "{left}");
    }
}

#[test]
fn an_invitations_links_and_the_senders_unsubscribe_address_are_never_touched() {
    let invitation = LinkRules { untouched: true, ..LinkRules::default() };
    assert_eq!(both(WRITTEN, &invitation), (WRITTEN.to_string(), None));
    let listed = LinkRules { keep: vec![WRITTEN.to_string()], ..LinkRules::default() };
    assert_eq!(both(WRITTEN, &listed), (WRITTEN.to_string(), None));
}

fn read(headers: &[(&str, &str)], attachments: Vec<Attachment>) -> MessageView {
    let headers: Vec<(String, String)> = headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
    let core = Core::start(FakePlatform::new(), move || {
        let mut mb = mailcraft_model::Mailbox::with_local_account("Avery", "avery@example.org");
        let account = mb.accounts[0].id;
        let folder = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
        let mut m = Message { account, folder, subject: "Offer".into(), ..Message::default() };
        m.body = mailcraft_model::Body { text: WRITTEN.into(), html: None };
        m.headers = headers;
        m.attachments = attachments;
        mb.add_message(m).unwrap();
        Session::at(mb, now(), 0)
    })
    .unwrap();
    let folders = block_on(core.folders(0)).unwrap();
    let inbox = folders.folders.iter().find(|f| f.kind == "inbox").unwrap().id;
    let id = block_on(core.messages(inbox, "all".into(), 0, 5)).unwrap().rows[0].id;
    block_on(Arc::clone(&core).message(id, 400.0, false)).unwrap()
}

#[test]
fn a_message_says_which_of_its_links_keep_their_codes() {
    assert_eq!(read(&[], Vec::new()).link_rules, LinkRules::default());
    let listed = read(&[("List-Unsubscribe", "<https://list.example/u?utm_source=x>, <mailto:leave@list.example>")], Vec::new()).link_rules;
    assert!(listed.keep.contains(&"https://list.example/u?utm_source=x".to_string()), "{listed:?}");
    assert!(!listed.untouched);
    let invited = read(&[], vec![Attachment::new("invite.ics", "text/calendar", b"BEGIN:VCALENDAR".to_vec())]).link_rules;
    assert!(invited.untouched);
}

#[test]
fn open_link_opens_the_address_it_is_handed() {
    let platform = FakePlatform::new();
    let core = Core::new(platform.clone()).unwrap();
    assert!(core.open_link(WRITTEN.to_string()).is_ok());
    assert_eq!(*platform.opened.lock().unwrap(), vec![WRITTEN.to_string()]);
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Addresses an HTML message has as ordinary text are links on the phone too (#3259). The people
//! and addresses are invented.

use mailcraft_html::Block;
use mailcraft_model::{FolderKind, Message};

use crate::Core;
use crate::blocks::{BlockKindView, BlockView, MAX_NODES, Pictures, SpanView, views};
use crate::compose::ComposeStart;
use crate::fake_tests::{FakePlatform, block_on, now};

fn spans(blocks: &[BlockView]) -> Vec<&SpanView> {
    let mut out = Vec::new();
    for b in blocks {
        out.extend(&b.spans);
        if let BlockKindView::Table { table } = &b.kind {
            out.extend(table.rows.iter().flat_map(|r| &r.cells).flat_map(|c| spans(&c.blocks)));
        }
    }
    out
}

#[test]
fn addresses_in_the_text_of_a_message_are_links() {
    let core = Core::start(FakePlatform::new(), || {
        let mut mb = mailcraft_model::Mailbox::with_local_account("Avery", "avery@example.org");
        let account = mb.accounts[0].id;
        let folder = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
        let mut m = Message { account, folder, subject: "Away".into(), ..Message::default() };
        m.body.html = Some("<p>Write to <b>ada.lovelace</b><i>@example.org</i> or see <a href=\"https://lumen.example/\">Lumen</a></p>".into());
        mb.add_message(m).unwrap();
        mailcraft_engine::Session::at(mb, now(), 0)
    })
    .unwrap();
    let inbox = block_on(core.folders(0)).unwrap().folders.iter().find(|f| f.kind == "inbox").unwrap().id;
    let id = block_on(core.messages(inbox, "all".into(), 0, 5)).unwrap().rows[0].id;
    let view = block_on(core.message(id, 390.0, false)).unwrap();
    let got: Vec<(&str, Option<&str>, bool, bool)> =
        spans(&view.blocks).into_iter().map(|s| (s.text.as_str(), s.link.as_deref(), s.bold, s.italic)).collect();
    let ada = Some("mailto:ada.lovelace@example.org");
    assert_eq!(
        got,
        [
            ("Write to ", None, false, false),
            ("ada.lovelace", ada, true, false),
            ("@example.org", ada, false, true),
            (" or see ", None, false, false),
            ("Lumen", Some("https://lumen.example/"), false, false)
        ]
    );
}

/// The spans that links add take no room of the words of a message at the phone's limit.
#[test]
fn links_leave_no_words_out_of_a_very_large_message() {
    // A block and a span each.
    let html = "<p>a <b>b</b> <i>c</i> <u>d</u> at a@example.org now</p>".repeat(MAX_NODES / 7);
    let mut blocks = mailcraft_html::parse(&html);
    let pictures = Pictures { has_part: &|_| false, width: 400, dark: false };
    let text = |views: &[BlockView]| spans(views).iter().map(|s| s.text.as_str()).collect::<String>();
    let before = text(&views(&blocks, &pictures));
    assert!(mailcraft_html::link_addresses(&mut blocks) > 0);
    let after = text(&views(&blocks, &pictures));
    assert!(after == before, "{} characters, {} before", after.len(), before.len());
}

/// Wherever the phone's limit falls, what was shown without the links is shown with them, and no
/// more: a link further down gives no room to a long paragraph before it, whose end would go.
#[test]
fn links_move_no_words_past_the_limit() {
    let long = format!("<p>{} TAIL<b>more</b><i>end</i></p>", "x".repeat(3_990));
    let pictures = Pictures { has_part: &|_| false, width: 400, dark: false };
    let text = |blocks: &[Block]| spans(&views(blocks, &pictures)).iter().map(|s| s.text.as_str()).collect::<String>();
    let mut tails = 0;
    for more in 0..12 {
        let html = format!(
            "{}{}{long}<p>to a@example.org now</p><p>or <b>b@exam</b>ple.org, <i>c</i></p>",
            "<p>a<b>b</b>c</p>".repeat(MAX_NODES / 4 - 3),
            "<p>x</p>".repeat(more)
        );
        let mut blocks = mailcraft_html::parse(&html);
        let before = text(&blocks);
        assert!(mailcraft_html::link_addresses(&mut blocks) > 0);
        let after = text(&blocks);
        assert!(after == before, "{more}: ends {:?}, {:?} before", after.get(after.len() - 20..), before.get(before.len() - 20..));
        tails += usize::from(before.contains("TAIL"));
    }
    // The limit fell before the long paragraph's end, and after it.
    assert!(tails > 0 && tails < 12, "{tails}");
}

/// What the phone shows of `html`, with the links made, and what of it leads somewhere.
fn shown_and_linked(html: &str) -> (String, String) {
    let mut blocks = mailcraft_html::parse(html);
    mailcraft_html::link_addresses(&mut blocks);
    let views = views(&blocks, &Pictures { has_part: &|_| false, width: 400, dark: false });
    let spans = spans(&views);
    let text = |linked: bool| spans.iter().filter(|s| !linked || s.link.is_some()).map(|s| s.text.as_str()).collect();
    (text(false), text(true))
}

/// An address the phone's limit cuts short is no link: what is seen of it would lead to the whole.
/// The limit falls between its spans, or between the blocks a long word is cut into.
#[test]
fn an_address_the_limit_cuts_short_is_no_link() {
    let spans = "<p>to <b>ada</b><i>.lovelace</i><u>@example.org</u> now</p>".to_string();
    let word = format!("<p>{}(https://example.org/notes)</p>", "x".repeat(3_990));
    for (html, start, address) in [(spans, "ada", "ada.lovelace@example.org"), (word, "https:", "https://example.org/notes")] {
        let (mut whole, mut parts) = (0, 0);
        for more in 0..12 {
            let html = format!("{}{}{html}", "<p>a<b>b</b>c</p>".repeat(MAX_NODES / 4 - 3), "<hr>".repeat(more));
            let (shown, linked) = shown_and_linked(&html);
            if shown.contains(address) {
                assert_eq!(linked, address, "{more}");
                whole += 1;
            } else {
                assert_eq!(linked, "", "{more}: {:?}", shown.get(shown.len().saturating_sub(40)..));
                parts += usize::from(shown.contains(start));
            }
        }
        assert!(whole > 0 && parts > 0, "{address}: {whole} whole, {parts} in part");
    }
}

/// One that is whole keeps its link when the same address, on the next line, is left out.
#[test]
fn a_whole_address_before_the_limit_keeps_its_link() {
    let html =
        format!("{}<hr><hr><p>{} a@example.org<br>a@example.org and more</p>", "<p>a<b>b</b>c</p>".repeat(MAX_NODES / 4 - 1), "x".repeat(3_980));
    let (shown, linked) = shown_and_linked(&html);
    assert!(shown.ends_with("x a@example.org"), "{:?}", shown.get(shown.len().saturating_sub(40)..));
    assert_eq!(linked, "a@example.org");
}

/// A message started from a found address is for the address that was shown.
#[test]
fn a_found_address_is_who_the_message_is_for() {
    let address = "ada%41b@example.org";
    let mut blocks = mailcraft_html::parse(&format!("<p>to {address}</p>"));
    mailcraft_html::link_addresses(&mut blocks);
    let link = blocks[0].spans.iter().find_map(|s| s.link.as_ref()).unwrap().to_string();
    let core = Core::start(FakePlatform::new(), || {
        mailcraft_engine::Session::at(mailcraft_model::Mailbox::with_local_account("Avery", "avery@example.org"), now(), 0)
    })
    .unwrap();
    let view = block_on(core.compose_start(ComposeStart::New { account: 0, mailto: Some(link) })).unwrap();
    assert_eq!(view.to.iter().map(|r| r.address.as_str()).collect::<Vec<_>>(), [address]);
}

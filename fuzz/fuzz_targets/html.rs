// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! HTML mail to display blocks, HTML pasted into the composer (its `data:` pictures given
//! addresses), a draft read back with its pictures in the text, and the original under a reply or
//! forward, which must never carry what runs or embeds. What the blocks repeat of the links and
//! fonts they name stays a small multiple of the input, with the links made of addresses in the
//! text too, which change nothing of the text.
#![no_main]

use mailcraft_html::{Block, BlockKind};

/// The bytes of text, links and fonts the blocks hold, counted once per span or picture.
fn held(blocks: &[Block], depth: usize) -> usize {
    let mut total = 0usize;
    for block in blocks {
        match &block.kind {
            BlockKind::Image { link, .. } => total += link.as_deref().map_or(0, str::len),
            BlockKind::Table(table) if depth < 64 => {
                for cell in table.rows.iter().flat_map(|r| &r.cells) {
                    total += held(&cell.blocks, depth + 1);
                }
            }
            _ => {}
        }
        for span in &block.spans {
            total += span.text.len() + span.link.as_deref().map_or(0, str::len) + span.font.as_deref().map_or(0, str::len);
        }
    }
    total
}

/// The text of the blocks, in reading order.
fn text(blocks: &[Block], depth: usize, out: &mut String) {
    for block in blocks {
        out.extend(block.spans.iter().map(|span| span.text.as_str()));
        if let BlockKind::Table(table) = &block.kind
            && depth < 64
        {
            for cell in table.rows.iter().flat_map(|r| &r.cells) {
                text(&cell.blocks, depth + 1, out);
            }
        }
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let html = String::from_utf8_lossy(data);
    let blocks = mailcraft_html::parse(&html);
    let held = held(&blocks, 0);
    assert!(held <= 8 * html.len() + 64 * 1024, "{held} bytes held from {} of input", html.len());
    // Addresses in the text made into links, for a message that is read: the same text, still
    // a small multiple of the input.
    let mut linked = blocks.clone();
    mailcraft_html::link_addresses(&mut linked);
    let (mut before, mut after) = (String::new(), String::new());
    text(&blocks, 0, &mut before);
    text(&linked, 0, &mut after);
    assert_eq!(before, after);
    let held = self::held(&linked, 0);
    assert!(held <= 10 * html.len() + 80 * 1024, "{held} bytes held with links from {} of input", html.len());
    let _ = mailcraft_mime_model::rich::from_html(&html);
    let _ = mailcraft_mime_model::rich::from_html_with_pictures(&html, &mut |_| Some(mailcraft_model::pictures::FIRST_ID));
    let _ = mailcraft_mime_model::rich::data_pictures_as_cid(&html);
    let quoted = mailcraft_html::quotable(&html).to_ascii_lowercase();
    for tag in ["<script", "<style", "<iframe", "<object", "<embed"] {
        assert!(!quoted.contains(tag), "{tag} carried");
    }
});

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `<img>` elements whose `cid:` pictures a body shows in place ([`shown_ids`]) are read as
//! the reading pane reads them, with its own tokenizer: a `cid:` the pane reads as text or skips
//! (inside `<script>`, `<style>`, `<title>`, `<textarea>` and the like, a doctype, another tag's
//! attribute value, past what the pane reads of the HTML) shows nothing, and its picture stays in
//! the attachment list; a picture the pane draws (right after a comment of any kind, its address
//! broken over lines) is shown in place. A picture one look of a message draws and another
//! doesn't, and a spacer, still count.

use proptest::prelude::*;

use crate::shown::{part_for, shown_ids};
use crate::{Attachment, Body, Message};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const ID: &str = "logo@a.example";

/// An inline PNG whose `Content-ID` is `id`.
fn picture(id: &str) -> Attachment {
    Attachment { content_id: id.into(), inline: true, ..Attachment::new("logo.png", "image/png", PNG.to_vec()) }
}

/// A message of `html` with an inline PNG whose `Content-ID` is [`ID`].
fn message(html: &str) -> Message {
    Message { body: Body { text: String::new(), html: Some(html.into()) }, attachments: vec![picture(ID)], ..Default::default() }
}

/// Whether the reading pane draws the part `id` names in its look `env`: a picture of what it
/// lays out of `html` whose address finds that part, as the pane finds it ([`part_for`]).
fn drawn_in(html: &str, env: &mailcraft_html::Env, id: &str) -> bool {
    let parts = [picture(id)];
    mailcraft_html::images(&mailcraft_html::parse_in(html, env).blocks)
        .iter()
        .any(|b| matches!(&b.kind, mailcraft_html::BlockKind::Image { src, .. } if part_for(&parts, src).is_some()))
}

/// [`drawn_in`] the wide light look.
fn drawn(html: &str, id: &str) -> bool {
    drawn_in(html, &mailcraft_html::Env::default(), id)
}

/// A `cid:` the pane never reads as an `<img>`: inside content it drops or shows as text, a
/// doctype or `<?…>` it ends at the first `>`, another tag's attribute value, an element of
/// another name, or an `src` past the attributes it keeps.
const NEVER_A_PICTURE: [&str; 23] = [
    "<script>const s = '<img src=\"cid:logo@a.example\">';</script>",
    "<!-- c --><script>const s = '<img src=\"cid:logo@a.example\">';</script>",
    "<!-- c --!><script>const s = '<img src=\"cid:logo@a.example\">';</script>",
    "<SCRIPT type=module>let s = '<img src=cid:logo@a.example>'</SCRIPT>",
    "<script>never ended <img src=\"cid:logo@a.example\">",
    "<style>/* <img src=\"cid:logo@a.example\"> */ p { color: red }</style>",
    "<title><img src=\"cid:logo@a.example\"></title>",
    "<iframe><img src=\"cid:logo@a.example\"></iframe>",
    "<noembed><img src=\"cid:logo@a.example\"></noembed>",
    "<noframes><img src=\"cid:logo@a.example\"></noframes>",
    "<textarea><img src=\"cid:logo@a.example\"></textarea>",
    "<xmp><img src=\"cid:logo@a.example\"></xmp>",
    "<!DOCTYPE html PUBLIC \"<img src='cid:logo@a.example'>\"><p>Hello</p>",
    "<?xml version=\"1.0\" <img src='cid:logo@a.example'>?><p>Hello</p>",
    "<! <img src='cid:logo@a.example'> ><p>Hello</p>",
    "<a title='<img src=\"cid:logo@a.example\">'>Logo</a>",
    "<p title=\"<img src=cid:logo@a.example>\">Hello</p>",
    "<p>Hello</p title=\"<img src='cid:logo@a.example'>\">",
    "<img.x src=\"cid:logo@a.example\">",
    "<img:x src=\"cid:logo@a.example\">",
    "<img a0 a1 a2 a3 a4 a5 a6 a7 a8 a9 b0 b1 b2 b3 b4 b5 b6 b7 b8 b9 c0 c1 c2 c3 c4 c5 c6 c7 c8 c9 d0 d1 src=\"cid:logo@a.example\">",
    "<image src=\"cid:logo@a.example\">",
    "<p>cid:logo@a.example</p>",
];

/// A picture the pane draws, written in ways a reading of its own may miss: right after a comment
/// of each kind the pane ends, its address broken over lines or padded as the pane reads it.
const A_PICTURE: [&str; 13] = [
    "<img src=\"cid:logo@a.example\">",
    "<!-- a --><img src=\"cid:logo@a.example\">",
    "<!-- a --!><img src=\"cid:logo@a.example\">",
    "<!----><img src=\"cid:logo@a.example\">",
    "<!--><img src=\"cid:logo@a.example\">",
    "<!---><img src=\"cid:logo@a.example\">",
    "<!--><img src=\"cid:logo@a.example\"><!-- a -->",
    "<!DOCTYPE html><?xml x?><! x ><img src=\"cid:logo@a.example\">",
    "<script>x</script><img src=\"cid:logo@a.example\">",
    "<img src=\"cid:logo@a.\r\nexample\">",
    "<img src=\"ci&#9;d:logo@a.exam&#10;ple\">",
    "<img src=\"&nbsp;cid:logo@a.example\">",
    "<p title=\"a>b\"><img src=\"cid:logo@a.example\"></p>",
];

#[test]
fn a_cid_the_pane_reads_as_no_picture_leaves_the_part_listed() {
    let mut wrong = Vec::new();
    for html in NEVER_A_PICTURE {
        assert!(!drawn(html, ID), "the pane draws it: {html}");
        // Its picture is neither drawn nor left out of the list, the paperclip, `has:attachment`.
        let m = message(html);
        if shown_ids(html).shows(ID) || m.listed_attachments().count() != 1 || !m.has_attachments() {
            wrong.push(html);
        }
    }
    assert!(wrong.is_empty(), "never drawn, and not listed:\n{}", wrong.join("\n"));
}

#[test]
fn a_picture_the_pane_draws_is_shown_in_place() {
    let mut wrong = Vec::new();
    for html in A_PICTURE {
        assert!(drawn(html, ID), "the pane draws nothing: {html}");
        let m = message(html);
        if !shown_ids(html).shows(ID) || m.listed_attachments().count() != 0 || m.has_attachments() {
            wrong.push(html);
        }
    }
    assert!(wrong.is_empty(), "drawn, and listed as a file as well:\n{}", wrong.join("\n"));
}

/// A picture one look of a message draws and another leaves out (a style under `@media` hides it
/// in the wide pane, the narrow one draws it) counts as one the body shows: the ids also choose
/// the parts brought in for the pane to draw, in any look. So does a spacer of two pixels or
/// less, which is no file to list.
#[test]
fn a_picture_one_look_draws_and_a_spacer_still_count() {
    let responsive = "<style>.narrow { display: none } @media (max-width: 600px) { .narrow { display: block } }</style>\
                      <img class=narrow src=\"cid:logo@a.example\">";
    let (envs, every) = mailcraft_html::media_envs(&mailcraft_html::media_lists(responsive));
    assert!(every && envs.len() > 1);
    assert!(!drawn(responsive, ID) && envs.iter().any(|env| drawn_in(responsive, env, ID)), "drawn in the narrow look only");
    assert!(shown_ids(responsive).shows(ID));
    let spacer = "<img src=\"cid:logo@a.example\" width=1 height=1>";
    assert!(!drawn(spacer, ID));
    assert!(shown_ids(spacer).shows(ID) && message(spacer).listed_attachments().count() == 0);
}

/// The pane reads at most `MAX_INPUT` bytes of the HTML besides the pictures written into it
/// (`data:`), in every look: a picture named past that is never drawn, and is listed. The ids
/// are whole all the same: the pane can draw no other.
#[test]
fn a_picture_past_what_the_pane_reads_is_listed() {
    let past = format!("<p>{}</p><img src=\"cid:logo@a.example\">", "a".repeat(mailcraft_html::MAX_INPUT));
    assert!(!drawn(&past, ID));
    let ids = shown_ids(&past);
    assert!(!ids.shows(ID) && ids.is_whole());
    let m = message(&past);
    assert!(m.listed_attachments().count() == 1 && m.has_attachments());
    // The text of a picture written into the message isn't counted: one named after it, within
    // what is read besides, is drawn.
    let written = format!(
        "<img src=\"data:image/png;base64,{}\"><p>{}</p><img src=\"cid:logo@a.example\">",
        "A".repeat(64 * 1024),
        "a".repeat(mailcraft_html::MAX_INPUT - 1024)
    );
    assert!(drawn(&written, ID));
    assert!(shown_ids(&written).shows(ID) && message(&written).listed_attachments().count() == 0);
}

/// A picture behind a box (#601) is drawn by its `cid:` address, but no `<img>` asks for it: its
/// part stays listed.
#[test]
fn a_picture_behind_a_box_stays_listed() {
    let html = "<table background=\"cid:logo@a.example\" width=600><tr><td>Hello</td></tr></table>";
    let blocks = mailcraft_html::parse(html);
    assert!(mailcraft_html::bg_pictures(&blocks).iter().any(|b| b.src == "cid:logo@a.example"));
    assert!(!drawn(html, ID) && !shown_ids(html).shows(ID));
    assert_eq!(message(html).listed_attachments().count(), 1);
}

/// The messages of the corpus that imitate ordinary mail: a part is shown in place exactly when
/// some look of the message draws it.
#[test]
fn the_corpus_shows_in_place_what_the_pane_draws() {
    use mailcraft_html::corpus::{MISSING_PICTURE, PICTURES, messages};
    let ids: Vec<&str> = PICTURES.iter().map(|(id, ..)| *id).chain([MISSING_PICTURE, "not-attached@evil.example"]).collect();
    let mut asked = 0;
    for (name, html) in messages() {
        let (envs, every) = mailcraft_html::media_envs(&mailcraft_html::media_lists(html));
        assert!(every, "{name}");
        let shown = shown_ids(html);
        for id in &ids {
            let drawn = envs.iter().any(|env| drawn_in(html, env, id));
            assert_eq!(shown.shows(id), drawn, "{id} in {name}");
            asked += usize::from(drawn);
        }
    }
    assert!(asked >= 15, "{asked}");
}

/// An id `html` names: for the tag soup below.
const IDS: [&str; 3] = ["a@x.example", "b@x.example", "c@x.example"];

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]
    /// Tag soup made of the pieces a reading of its own trips on: a part is shown in place
    /// exactly when the pane draws it (nothing here is hidden by the layout).
    #[test]
    fn shown_in_place_exactly_when_the_pane_draws_it(pieces in proptest::collection::vec(prop_oneof![
        Just("<img src=\"cid:a@x.example\">"), Just("<img src='cid:b@x.example'>"), Just("<IMG SRC=cid:c@x.example>"),
        Just("<img"), Just(" src=\"cid:a@x.example\""), Just(" alt=x"), Just("/>"),
        Just("<script>"), Just("</script>"), Just("<style>"), Just("</style>"), Just("<title>"), Just("</title>"),
        Just("<textarea>"), Just("</textarea>"), Just("<xmp>"), Just("</xmp>"), Just("<iframe>"), Just("</iframe>"),
        Just("<noembed>"), Just("</noembed>"), Just("<noframes>"), Just("</noframes>"),
        Just("<!--"), Just("-->"), Just("<!-->"), Just("<!--->"), Just("--!>"), Just("<!DOCTYPE html "), Just("<?x "), Just("<! "),
        Just(">"), Just("\""), Just("'"), Just("<a title=\""), Just("<p title='"), Just("</p "), Just("<img.x"), Just("</"),
        Just("<b>"), Just("</b>"), Just("<p>"), Just("Hello "), Just("<"), Just("&lt;"), Just("\r\n"), Just("<svg>"), Just("</svg>"),
        Just("<table><tr><td>"), Just("</td></tr></table>"), Just("<a href=\"https://a.example/\">"), Just("</a>"),
    ], 0..40)) {
        let html: String = pieces.concat();
        let ids = shown_ids(&html);
        for id in IDS {
            prop_assert_eq!(ids.shows(id), drawn(&html, id), "{} in {:?}", id, html);
        }
    }
}

/// Rough cost of [`shown_ids`] on one large body and on many small ones, the first time and once
/// it is remembered
/// (`cargo test -p mailcraft-model --release shown_ids_cost -- --ignored --nocapture`).
#[test]
#[ignore = "a timing note, not a check"]
fn shown_ids_cost() {
    use std::time::Instant;
    let row = "<tr><td class=col style='padding:4px'><p style='font:14px Arial'>Autumn offers on everything in store, \
               this week only.</p><img src=\"https://a.example/p.png\" width=120 height=40 alt=\"Offer\"></td></tr>";
    let large =
        format!("<html><head><style>.col{{color:#123}}</style></head><body><table>{}</table></body></html>", row.repeat(1_000_000 / row.len()));
    let signature = "<p class=MsoNormal><span style='font-family:\"Calibri\",sans-serif'>Thanks,<o:p></o:p></span></p>\
                     <p class=MsoNormal><img width=96 height=32 id=\"Picture_1\" src=\"cid:image001.png@01DB0000.0000AAAA\" alt=\"Logo\"></p>";
    let small = format!(
        "<html><head><style>p.MsoNormal{{margin:0}}</style></head><body>{}{signature}</body></html>",
        "<p class=MsoNormal>Hello there, the figures are attached.</p>".repeat(40)
    );
    let plain = "<p>Hello there, the figures are attached.</p>".repeat(40);
    // A reply as a desktop mail program writes one: a style sheet in a conditional comment, a
    // paragraph of spans for each line, its signature picture, the quoted thread below.
    let line = "<p class=MsoNormal><span style='font-size:11.0pt;font-family:\"Calibri\",sans-serif;color:#1F497D'>\
                Please find the revised figures for the third quarter below.<o:p></o:p></span></p>\r\n";
    let fonts = "@font-face {font-family:\"Cambria Math\"; panose-1:2 4 5 3 5 4 6 3 2 4;}\r\n".repeat(40);
    let reply = format!(
        "<html xmlns:o=\"urn:schemas-microsoft-com:office:office\"><head><meta charset=utf-8><!--[if !mso]><style>v\\:* \
         {{behavior:url(#default#VML);}}</style><![endif]--><style><!--\r\n{fonts}p.MsoNormal {{margin:0cm;}}\r\n--></style></head>\
         <body lang=EN-GB link=\"#0563C1\"><div class=WordSection1>{}{signature}<div style='border:none;border-top:solid #E1E1E1 1.0pt'>\
         {}</div></div></body></html>",
        line.repeat(150),
        line.repeat(150)
    );
    let corpus = mailcraft_html::corpus::messages();
    let t = Instant::now();
    for _ in 0..1_000 {
        for (_, html) in &corpus {
            let _ = shown_ids(html);
        }
    }
    let bytes: usize = corpus.iter().map(|(_, html)| html.len()).sum();
    println!("the corpus: {} messages, {bytes} bytes, {:?} for all of them", corpus.len(), t.elapsed() / 1_000);
    // The most a sender can ask for: as many looks as are told apart, and a hidden picture none draws.
    let looks: String = (0..40).map(|i| format!("@media (max-width: {}px) {{ .x{i} {{ color: red }} }}", 300 + i * 10)).collect();
    let hostile = format!("<style>{looks}</style><p hidden><img src=cid:a></p>{}", "<p>x</p>".repeat(mailcraft_html::MAX_INPUT / 9));
    let written = format!("<img src=\"data:image/png;base64,{}\">{small}", "A".repeat(8 << 20));
    for (name, html, times) in [
        ("a hostile mail", &hostile, 20),
        ("8 MB written into it", &written, 20),
        ("a newsletter", &large, 20),
        ("a reply", &reply, 1_000),
        ("a mail with a signature picture", &small, 10_000),
        ("no <img>", &plain, 10_000),
    ] {
        // (Each a body of its own.)
        let others: Vec<String> = (0..20).map(|i| format!("{html}<!--{i}-->")).collect();
        let t = Instant::now();
        others.iter().for_each(|html| drop(shown_ids(html)));
        println!("{name}: {:?} the first time", t.elapsed() / 20);
        let _ = shown_ids(html);
        let t = Instant::now();
        let mut n = 0;
        for _ in 0..times {
            n += usize::from(shown_ids(html).shows("image001.png@01DB0000.0000AAAA"));
        }
        let each = t.elapsed() / times;
        println!("{name}: {} bytes, {each:?} each ({n} of {times} show the logo)", html.len());
    }
}

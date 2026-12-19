// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests of [`super`]: containers built here byte by byte as APPNOTE.TXT lays them out, so that
//! cut, lying and hostile ones can be made as exactly as sound ones.

use std::io::Write as _;

use super::*;

/// A ZIP archive of `members` (name, method, bytes), the way a writer lays it out: local
/// headers, then the central directory, then its end record.
fn zip_of(members: &[(&str, u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, method, body) in members {
        let stored: Vec<u8> = match method {
            8 => {
                let mut c = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                c.write_all(body).unwrap();
                c.finish().unwrap()
            }
            _ => body.to_vec(),
        };
        let local_at = out.len() as u32;
        out.extend(b"PK\x03\x04");
        out.extend(20u16.to_le_bytes()); // version
        out.extend(0u16.to_le_bytes()); // flags
        out.extend(method.to_le_bytes());
        out.extend([0u8; 8]); // time, date
        out.extend((stored.len() as u32).to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes()); // extra
        out.extend(name.as_bytes());
        out.extend(&stored);
        central.extend(b"PK\x01\x02");
        central.extend(20u16.to_le_bytes()); // made by
        central.extend(20u16.to_le_bytes()); // needed
        central.extend(0u16.to_le_bytes()); // flags
        central.extend(method.to_le_bytes());
        central.extend([0u8; 8]); // time, date
        central.extend((stored.len() as u32).to_le_bytes());
        central.extend((body.len() as u32).to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend(0u16.to_le_bytes()); // extra len
        central.extend(0u16.to_le_bytes()); // comment len
        central.extend(0u16.to_le_bytes()); // disk start
        central.extend(0u16.to_le_bytes()); // internal attrs
        central.extend(0u32.to_le_bytes()); // external attrs
        central.extend(local_at.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let cd_at = out.len() as u32;
    out.extend(&central);
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]); // disks
    out.extend((members.len() as u16).to_le_bytes());
    out.extend((members.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(cd_at.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // comment
    out
}

const DOC: &[u8] = br#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Rechnung 2026</w:t></w:r></w:p><w:p><w:r><w:t>f&#252;r Timelkam</w:t></w:r></w:p></w:body></w:document>"#;

#[test]
fn a_docx_gives_its_documents_text() {
    let zip = zip_of(&[("word/document.xml", 8, DOC), ("word/styles.xml", 8, b"<x>no</x>")]);
    let text = text("Rechnung.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", &zip).unwrap();
    assert_eq!(text.trim(), "Rechnung 2026 f\u{fc}r Timelkam");
}

#[test]
fn a_stored_member_reads_too() {
    let zip = zip_of(&[("word/document.xml", 0, DOC)]);
    let text = text("a.docm", "application/octet-stream", &zip).unwrap();
    assert!(text.contains("Rechnung 2026"));
}

#[test]
fn a_sheet_reads_strings_and_sheets() {
    let zip = zip_of(&[
        ("xl/sharedStrings.xml", 8, b"<sst><si><t>Gesamt</t></si></sst>"),
        ("xl/worksheets/sheet1.xml", 8, b"<worksheet><v>762.00</v></worksheet>"),
        ("xl/styles.xml", 8, b"<styleSheet><t>no</t></styleSheet>"),
    ]);
    let text = text("miete.xlsx", "", &zip).unwrap();
    assert!(text.contains("Gesamt") && text.contains("762.00") && !text.contains("no"));
}

#[test]
fn cut_and_lying_containers_are_errors_not_panics() {
    assert!(text("a.docx", "", b"").is_err());
    assert!(text("a.docx", "", b"PK\x05\x06").is_err());
    let zip = zip_of(&[("word/document.xml", 8, DOC)]);
    for cut in [zip.len() - 1, zip.len() / 2, 40] {
        let _ = text("a.docx", "", &zip[..cut]); // an error or less text; never a panic
    }
    // A central directory that points past the end.
    let mut lying = zip.clone();
    let n = lying.len();
    lying[n - 6..n - 2].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(text("a.docx", "", &lying).is_err());
    // Garbage that is no container at all.
    assert!(text("a.pptx", "", &[0xAA; 500]).is_err());
}

#[test]
fn a_zip_bomb_ends_at_the_cap() {
    // 64 MB of zeros deflate to a few KB; the member must be cut at MAX_MEMBER_OUT.
    let zeros = vec![0u8; 64 << 20];
    let zip = zip_of(&[("word/document.xml", 8, &zeros)]);
    assert!(zip.len() < 1 << 20, "the test's own file stays small: {} bytes", zip.len());
    let member = {
        let mut z = Zip::open(&zip).unwrap();
        z.next().unwrap().unwrap()
    };
    let out = member.read_capped(MAX_MEMBER_OUT).unwrap();
    assert_eq!(out.len(), MAX_MEMBER_OUT);
}

#[test]
fn text_files_decode_as_their_charset_says() {
    let t = text("notiz.txt", "text/plain", "Gr\u{fc}\u{df}e".as_bytes()).unwrap();
    assert_eq!(t, "Gr\u{fc}\u{df}e");
    // Windows-1252 bytes: no error, and the ASCII parts survive whatever `guess` decides.
    let t = text("alt.csv", "", b"Gr\xfc\xdfe, das dauerte l\xe4nger;betrag;12,50").unwrap();
    assert!(t.contains("betrag;12,50"), "{t}");
    // A kind nobody reads: no text, no error.
    assert_eq!(text("bild.png", "image/png", &[1, 2, 3]).unwrap(), "");
}

#[test]
fn long_text_is_cut_at_the_cap() {
    let long = "a".repeat(MAX_TEXT + 1000);
    let t = text("l.log", "", long.as_bytes()).unwrap();
    assert_eq!(t.len(), MAX_TEXT);
}

#[test]
fn inline_runs_do_not_split_a_word() {
    // Word splits a run wherever it pleases; only block ends separate words.
    let doc = br#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>In</w:t></w:r><w:r><w:t>voice</w:t></w:r></w:p><w:p><w:r><w:t>zwei</w:t></w:r></w:p></w:body></w:document>"#;
    let zip = zip_of(&[("word/document.xml", 8, doc)]);
    let text = text("a.docx", "", &zip).unwrap();
    assert_eq!(text.trim(), "Invoice zwei");
}

#[test]
fn cdata_is_read_too() {
    let doc = br#"<sst><si><t>vor</t></si><si><![CDATA[Im Vertrag <steht>]]></si></sst>"#;
    let zip = zip_of(&[("xl/sharedStrings.xml", 8, doc)]);
    let text = text("a.xlsx", "", &zip).unwrap();
    assert!(text.contains("Im Vertrag <steht>"), "{text}");
}

#[test]
fn an_end_record_signature_in_a_comment_leads_nowhere() {
    let mut zip = zip_of(&[("word/document.xml", 8, DOC)]);
    // Junk after the record, holding the record's own signature: not a candidate that counts.
    zip.extend(b"trailing junk PK\x05\x06 and more");
    let text = text("a.docx", "", &zip).unwrap();
    assert!(text.contains("Rechnung 2026"), "{text}");
}

#[test]
fn a_document_without_its_main_part_is_refused() {
    let zip = zip_of(&[("word/styles.xml", 8, b"<w:styles xmlns:w=\"x\"/>")]);
    assert!(text("a.docx", "", &zip).is_err());
    let zip = zip_of(&[("unrelated.txt", 0, b"hello")]);
    assert!(text("a.pptx", "", &zip).is_err());
}

#[test]
fn the_text_cap_counts_characters() {
    let long = "\u{e9}".repeat(MAX_TEXT + 5_000);
    let t = text("l.log", "", long.as_bytes()).unwrap();
    assert_eq!(t.chars().count(), MAX_TEXT);
}

/// An Office document stops taking parts at the cap in characters too, not in bytes: three
/// slides of 70,000 `é` (140,000 bytes each) all count towards the 200,000 kept.
#[test]
fn an_office_documents_parts_count_characters() {
    let slide = format!("<p:sld><a:t>{}</a:t></p:sld>", "\u{e9}".repeat(70_000));
    let zip = zip_of(&[
        ("ppt/slides/slide1.xml", 8, slide.as_bytes()),
        ("ppt/slides/slide2.xml", 8, slide.as_bytes()),
        ("ppt/slides/slide3.xml", 8, slide.as_bytes()),
    ]);
    assert_eq!(text("a.pptx", "", &zip).unwrap().chars().count(), MAX_TEXT);
}

#[test]
fn adjacent_cells_and_word_tabs_stay_apart() {
    let sheet = br#"<worksheet><sheetData><row><c><v>100</v></c><c><v>250</v></c></row><row><c t="inlineStr"><is><t>Alpha</t></is></c><c t="inlineStr"><is><t>Beta</t></is></c></row></sheetData></worksheet>"#;
    let zip = zip_of(&[("xl/worksheets/sheet1.xml", 8, sheet)]);
    assert_eq!(text("a.xlsx", "", &zip).unwrap().trim(), "100 250 Alpha Beta");
    let doc = br#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Name</w:t><w:tab/><w:t>Wert</w:t><w:br/><w:t>Ende</w:t></w:r></w:p></w:body></w:document>"#;
    let zip = zip_of(&[("word/document.xml", 8, doc)]);
    assert_eq!(text("a.docx", "", &zip).unwrap().trim(), "Name Wert Ende");
}

/// Offsets a hostile container gives are checked before they are added to: on a 32-bit target
/// (wasm) `0xFFFF_FFFE + 4` would overflow.
#[test]
fn hostile_offsets_near_the_top_are_errors_not_panics() {
    let zip = zip_of(&[("word/document.xml", 8, DOC)]);
    let n = zip.len();
    // The end record's directory offset.
    let mut far_directory = zip.clone();
    far_directory[n - 6..n - 2].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes());
    assert!(text("a.docx", "", &far_directory).is_err());
    // The directory entry's local header offset (46 bytes in, 4 of them, at 42).
    let cd_at = u32le(&zip, n - 6).unwrap() as usize;
    let mut far_local = zip.clone();
    far_local[cd_at + 42..cd_at + 46].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes());
    assert!(text("a.docx", "", &far_local).is_err());
    // What a 32-bit target would add: the top of `usize` holds no signature.
    assert!(!signed(&zip, usize::MAX - 1, b"PK\x03\x04"));
    assert!(signed(&zip, 0, b"PK\x03\x04"));
}

/// Word's tab and line breaks written as a pair (`<w:tab></w:tab>`) separate words as the empty
/// form does; an inline run's end still doesn't.
#[test]
fn paired_tabs_and_breaks_stay_apart() {
    let doc = br#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Name</w:t><w:tab></w:tab><w:t>Wert</w:t><w:br></w:br><w:t>En</w:t></w:r><w:r><w:t>de</w:t><w:cr></w:cr><w:t>Schluss</w:t></w:r></w:p></w:body></w:document>"#;
    let zip = zip_of(&[("word/document.xml", 8, doc)]);
    assert_eq!(text("a.docx", "", &zip).unwrap().trim(), "Name Wert Ende Schluss");
}

fn utf16(text: &str, little: bool, bom: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if bom {
        out.extend(if little { [0xFF, 0xFE] } else { [0xFE, 0xFF] });
    }
    for unit in text.encode_utf16() {
        out.extend(if little { unit.to_le_bytes() } else { unit.to_be_bytes() });
    }
    out
}

/// A document part in UTF-16, with its byte order mark or known by how `<?` begins it, is read
/// as text; it is not taken for broken UTF-8.
#[test]
fn a_utf16_document_part_is_read() {
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?><w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Gr&#252;&#223;e aus Wien</w:t></w:r></w:p><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>"#,
        "Stra\u{df}e \u{fc}"
    );
    for (little, bom) in [(true, true), (false, true), (true, false), (false, false)] {
        let part = utf16(&doc, little, bom);
        let zip = zip_of(&[("word/document.xml", 8, &part)]);
        assert_eq!(text("a.docx", "", &zip).unwrap().trim(), "Gr\u{fc}\u{df}e aus Wien Stra\u{df}e \u{fc}", "little {little}, bom {bom}");
    }
    // An unpaired surrogate and an odd last byte: no panic, the rest is read.
    let mut part = utf16(r#"<?xml version="1.0"?><sst><si><t>vor</t></si></sst>"#, true, true);
    part.extend([0x00, 0xD8, 0x41]);
    let zip = zip_of(&[("xl/sharedStrings.xml", 8, &part)]);
    assert!(text("a.xlsx", "", &zip).unwrap().contains("vor"));
}

/// #2394 review: directory entries that all point at one member are not each read in full: no more
/// compressed bytes are taken, all members together, than the container holds.
#[test]
fn entries_sharing_one_member_read_no_more_than_the_container_holds() {
    let doc = format!(r#"<w:document xmlns:w="x"><w:body><w:p><w:r><w:t>Rechnung</w:t></w:r></w:p>{}</w:body></w:document>"#, " ".repeat(2_000));
    let one = zip_of(&[("word/document.xml", 0, doc.as_bytes())]);
    let n = one.len();
    let cd_at = u32le(&one, n - 6).unwrap() as usize;
    let entry = &one[cd_at..n - 22];
    let mut zip = one[..cd_at].to_vec();
    let times = 200u16;
    for _ in 0..times {
        zip.extend(entry);
    }
    zip.extend(b"PK\x05\x06");
    zip.extend([0u8; 4]);
    zip.extend(times.to_le_bytes());
    zip.extend(times.to_le_bytes());
    zip.extend(((entry.len() * usize::from(times)) as u32).to_le_bytes());
    zip.extend((cd_at as u32).to_le_bytes());
    zip.extend(0u16.to_le_bytes());
    let read = text("a.docx", "", &zip).unwrap().matches("Rechnung").count();
    assert!(read >= 1, "the member is read");
    assert!(read <= zip.len() / doc.len(), "{read} times, of {} bytes, each {} bytes", zip.len(), doc.len());
    assert!(read < usize::from(times));
}

/// #2394 review: a UTF-16 part whose text is longer than [`MAX_MEMBER_OUT`] in UTF-8 is cut there,
/// on a character's end.
#[test]
fn a_utf16_part_gives_at_most_the_member_cap() {
    // U+3042 is two bytes in UTF-16 and three in UTF-8: 3 Mi of them are 6 MiB in, 9 MiB out.
    let mut part = vec![0xFF, 0xFE];
    part.extend(std::iter::repeat_n(0x3042u16.to_le_bytes(), 3 << 20).flatten());
    let out = utf16_to_utf8(&part).unwrap();
    assert!(out.len() <= MAX_MEMBER_OUT && out.len() > MAX_MEMBER_OUT - 3, "{}", out.len());
    assert!(out.chars().all(|c| c == '\u{3042}'));
}

/// #2394 review: a first document part whose compressed size alone is more than the whole file
/// is a corrupt container: an error, not a document with no text.
#[test]
fn a_first_part_larger_than_the_file_is_an_error() {
    let mut zip = zip_of(&[("word/document.xml", 0, DOC)]);
    let n = zip.len();
    let cd_at = u32le(&zip, n - 6).unwrap() as usize;
    let too_big = (n as u32 + 1).to_le_bytes();
    zip[cd_at + 20..cd_at + 24].copy_from_slice(&too_big);
    assert!(text("a.docx", "", &zip).is_err(), "{:?}", text("a.docx", "", &zip));
}

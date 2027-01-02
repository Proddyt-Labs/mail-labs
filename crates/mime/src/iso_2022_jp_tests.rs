// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Japanese text in ISO-2022-JP, cut into pieces (#2397). An encoded-word must end back in ASCII
//! (RFC 2047 section 3, RFC 1468), and senders close RFC 2231 pieces the same way, so where the
//! cut falls inside Japanese text the next piece opens with an escape sequence straight after the
//! one that closed the piece before: read together, they still give the text, with no U+FFFD.

use crate::header::parse_params;
use crate::{decode_words, parse};

#[test]
fn iso_2022_jp_words_in_a_row_are_one_text() {
    // 会議の + 件, each word closing with ESC ( B.
    assert_eq!(decode_words("=?ISO-2022-JP?B?GyRCMnE1RCROGyhC?= =?ISO-2022-JP?B?GyRCN28bKEI=?="), "会議の件");
    assert_eq!(decode_words("Re: =?iso-2022-jp?B?GyRCMnE1RCROGyhC?=\r\n =?ISO-2022-JP?B?GyRCN28bKEI=?= (2)"), "Re: 会議の件 (2)");
    // 山田 + 太郎: the set's other name, and the Q encoding.
    assert_eq!(decode_words("=?csISO2022JP?B?GyRCOzNFRBsoQg==?= =?csISO2022JP?B?GyRCQkBPOhsoQg==?="), "山田太郎");
    assert_eq!(decode_words("=?ISO-2022-JP?Q?=1B$B;3ED=1B(B?= =?ISO-2022-JP?Q?=1B$BB@O:=1B(B?="), "山田太郎");
    // Three in a row: 山田 + 太 + 郎.
    assert_eq!(decode_words("=?ISO-2022-JP?Q?=1B$B;3ED=1B(B?= =?ISO-2022-JP?Q?=1B$BB@=1B(B?= =?ISO-2022-JP?Q?=1B$BO:=1B(B?="), "山田太郎");
}

#[test]
fn iso_2022_jp_parameter_pieces_are_one_name() {
    // RFC 2231 continuations: 請求 + 書.pdf, each piece closing with ESC ( B.
    let pieces = parse_params("attachment; filename*0*=ISO-2022-JP''%1B%24B%40A5a%1B%28B; filename*1*=%1B%24B%3Dq%1B%28B.pdf");
    // Encoded-words in a parameter, as many senders write them: 見積 + 書.pdf.
    let words = parse_params("application/pdf; name=\"=?ISO-2022-JP?B?GyRCOCtAURsoQg==?= =?ISO-2022-JP?B?GyRCPXEbKEIucGRm?=\"");
    assert_eq!((pieces.text("filename").as_deref(), words.text("name").as_deref()), (Some("請求書.pdf"), Some("見積書.pdf")));
}

#[test]
fn a_japanese_message_has_no_stray_characters() {
    let m = parse(
        b"From: =?ISO-2022-JP?B?GyRCOzNFRBsoQg==?= =?ISO-2022-JP?B?GyRCQkBPOhsoQg==?= <yamada@example.org>\r\n\
          To: bob@example.org\r\n\
          Subject: =?ISO-2022-JP?B?GyRCMnE1RCROGyhC?=\r\n =?ISO-2022-JP?B?GyRCN28bKEI=?=\r\n\
          MIME-Version: 1.0\r\n\
          Content-Type: multipart/mixed; boundary=\"b\"\r\n\
          \r\n\
          --b\r\n\
          Content-Type: text/plain; charset=us-ascii\r\n\
          \r\n\
          See attached.\r\n\
          --b\r\n\
          Content-Type: application/pdf; name=\"=?ISO-2022-JP?B?GyRCOCtAURsoQg==?= =?ISO-2022-JP?B?GyRCPXEbKEIucGRm?=\"\r\n\
          Content-Disposition: attachment\r\n\
          Content-Transfer-Encoding: base64\r\n\
          \r\n\
          JVBERg==\r\n\
          --b\r\n\
          Content-Type: application/pdf\r\n\
          Content-Disposition: attachment; filename*0*=iso-2022-jp''%1B%24B%40A5a%1B%28B; filename*1*=%1B%24B%3Dq%1B%28B.pdf\r\n\
          Content-Transfer-Encoding: base64\r\n\
          \r\n\
          JVBERg==\r\n\
          --b--\r\n",
    );
    let names: Vec<&str> = m.attachments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!((m.from.name.as_str(), m.subject.as_str(), names), ("山田太郎", "会議の件", vec!["見積書.pdf", "請求書.pdf"]));
}

#[test]
fn pieces_are_still_read_together() {
    // An ISO-2022-JP word cut before going back to ASCII (against RFC 2047 section 3): 会 | 議.
    assert_eq!(decode_words("=?ISO-2022-JP?Q?=1B$B2q?= =?ISO-2022-JP?Q?5D=1B(B?="), "会議");
    // A UTF-8 character cut between two words, or two RFC 2231 pieces.
    assert_eq!(decode_words("=?UTF-8?Q?caf=C3?= =?UTF-8?Q?=A9!?="), "café!");
    assert_eq!(parse_params("x; n*0*=utf-8''caf%C3; n*1*=%A9").text("n").as_deref(), Some("café"));
    // In any other character set, escape bytes are text and stay.
    assert_eq!(decode_words("=?UTF-8?Q?a=1B(B?= =?UTF-8?Q?=1B$Bb?="), "a\u{1b}(B\u{1b}$Bb");
    assert_eq!(parse_params("x; n*0*=utf-8''a%1B(B; n*1*=%1B$Bb").text("n").as_deref(), Some("a\u{1b}(B\u{1b}$Bb"));
}

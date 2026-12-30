// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A picture's mark is read as a pair (#2579, review of #2764): what stands between two pictures
//! stays text where it was, even when it reads as the id of the picture after it.

use mailcraft_model::pictures::FIRST_ID;

use super::*;

/// A number typed between two pictures stays text between them, even when it is the id the second
/// picture is taken under: the pictures and the text keep their order.
#[test]
fn a_number_between_two_pictures_stays_text_between_them() {
    let typed = FIRST_ID + 1;
    let html = format!("<p><img src=\"cid:a@x\">{typed}<img src=\"cid:b@x\"></p>");
    let mut next = FIRST_ID;
    let back = from_html_with_pictures(&html, &mut |_| {
        let id = next;
        next += 1;
        Some(id)
    });
    assert_eq!(back.text(), format!("{OBJECT}{typed}{OBJECT}"));
    assert_eq!(back.pictures(), [FIRST_ID, FIRST_ID + 1]);
    // Read as a paste is, by either reading.
    for tables in [false, true] {
        let mut next = FIRST_ID;
        let back = from_html_with_pasted_pictures(&html, tables, &mut |_| {
            let id = next;
            next += 1;
            Some(id)
        });
        assert_eq!(back.text(), format!("{OBJECT}{typed}{OBJECT}"), "{tables}");
    }
}

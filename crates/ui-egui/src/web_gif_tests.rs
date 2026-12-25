// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The GIF the emoji panel puts on the clipboard by its web address (`web_gif`).

use super::{file_name, gif_address, taken};

/// What Windows' emoji panel puts on the clipboard: the GIF's address and nothing else.
const PANEL: &str = r#"<!DOCTYPE><HTML><BODY><!--StartFragment --><img src="https://media2.giphy.com/media/v1.Y2lk/TJaB1LL040UeY/giphy.gif?cid=abc&ep=v1"><!--EndFragment --></BODY></HTML>"#;

#[test]
fn the_emoji_panels_html_is_a_gif_address() {
    assert_eq!(gif_address(PANEL).as_deref(), Some("https://media2.giphy.com/media/v1.Y2lk/TJaB1LL040UeY/giphy.gif?cid=abc&ep=v1"));
    // The scheme is written small, the rest as it is; an address written in HTML is read as a browser does.
    assert_eq!(gif_address(r#"<img src="HTTPS://cdn.example/a/B.GIF">"#).as_deref(), Some("https://cdn.example/a/B.GIF"));
    assert_eq!(gif_address(r#"<img src="https://cdn.example/a.gif?x=1&amp;y=2">"#).as_deref(), Some("https://cdn.example/a.gif?x=1&y=2"));
    // A character that is more than one byte at the place the scheme is cut is no scheme, and no panic.
    for html in [r#"<img src="https:/é/a.gif">"#, r#"<img src="é">"#, r#"<img src="">"#, r#"<img src="https://">"#] {
        assert_eq!(gif_address(html), None, "{html}");
    }
}

#[test]
fn nothing_but_one_secure_gif_alone_is_taken() {
    for html in [
        // Not a GIF, not secure, no host, a user name in it, not an address at all.
        r#"<img src="https://pics.example/cat.png">"#,
        r#"<img src="http://pics.example/a.gif">"#,
        r#"<img src="https:///a.gif">"#,
        r#"<img src="https://user:pw@pics.example/a.gif">"#,
        r#"<img src="cid:a.gif">"#,
        r#"<img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">"#,
        r#"<img src="https://pics.example/a.gif.exe">"#,
        r#"<img src="https://pics.example.gif">"#,
        // Words, a table, a rule or a second picture beside it are the HTML's.
        r#"<p>Look: <img src="https://pics.example/a.gif"></p>"#,
        r#"<img src="https://pics.example/a.gif"><table><tr><td>Jane Doe</td></tr></table>"#,
        r#"<img src="https://pics.example/a.gif"><hr>"#,
        r#"<img src="https://pics.example/a.gif"><img src="https://pics.example/b.gif">"#,
        "",
        "plain text",
    ] {
        assert_eq!(gif_address(html), None, "{html}");
    }
}

#[test]
fn a_gif_is_put_in_the_message_under_the_last_part_of_its_address() {
    assert_eq!(file_name("https://media2.giphy.com/media/x/giphy.gif?cid=abc"), "giphy.gif");
    assert_eq!(file_name("https://pics.example/a/b.gif#frag"), "b.gif");
    assert_eq!(file_name("https://pics.example/"), "picture.gif");
}

#[test]
fn what_was_downloaded_is_a_gif_by_its_own_bytes_or_it_is_not_taken() {
    let address = "https://media2.giphy.com/media/x/giphy.gif";
    let gif = b"GIF89a\x01\x00\x01\x00".to_vec();
    assert_eq!(taken(address, gif.clone()), Some(("giphy.gif".to_string(), gif)));
    assert_eq!(taken(address, b"GIF87a..".to_vec()).map(|(_, b)| b.len()), Some(8));
    // Not a GIF whatever the address says, or too large: not taken.
    assert_eq!(taken(address, b"<html>not found</html>".to_vec()), None);
    assert_eq!(taken(address, b"\x89PNG\r\n\x1a\n".to_vec()), None);
    assert_eq!(taken(address, Vec::new()), None);
    let mut big = b"GIF89a".to_vec();
    big.resize(mailcraft_model::pictures::MAX_PICTURE_BYTES + 1, 0);
    assert_eq!(taken(address, big), None);
}

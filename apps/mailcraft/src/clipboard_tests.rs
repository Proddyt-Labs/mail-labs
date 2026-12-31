// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use mailcraft_ui_egui::MAX_PICTURE_SIDE as MAX_SIDE;

#[test]
fn a_picture_on_the_clipboard_is_kept_as_png() {
    let png = png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    assert_eq!(super::png(2, 2, &[0; 8]), None);
    assert_eq!(super::png(0, 0, &[]), None);
    assert_eq!(super::png(MAX_SIDE + 1, 1, &[0; 4 * (MAX_SIDE + 1)]), None);
}

#[test]
fn the_html_is_taken_out_of_what_windows_hands_over() {
    assert_eq!(fragment("<b>x</b>"), "<b>x</b>");
    let windows = "Version:0.9\r\nStartHTML:00000097\r\nEndHTML:00000170\r\n<html><body>\r\n<!--StartFragment--><ul><li>a</li></ul><!--EndFragment-->\r\n</body></html>";
    assert_eq!(fragment(windows), "<ul><li>a</li></ul>");
    assert_eq!(fragment("Version:0.9\r\nStartHTML:1\r\n<p>y</p>"), "<p>y</p>");
    assert_eq!(fragment("Version:0.9\r\n<!--StartFragment-->no end"), "<!--StartFragment-->no end");
    assert_eq!(fragment("Version:"), "");
}

#[test]
fn a_spreadsheet_range_copied_on_windows_keeps_its_table() {
    // Excel opens the table and its columns before the start marker and closes it after the end one.
    let excel = "Version:1.0\r\nStartHTML:0000000105\r\n<html><body>\r\n<table border=0 cellpadding=0 cellspacing=0 width=128>\r\n \
                 <col width=64 span=2>\r\n<!--StartFragment-->\r\n <tr height=20>\r\n  <td height=20 class=xl65>PC55</td>\r\n  \
                 <td class=xl65>HP ZBook</td>\r\n </tr>\r\n <TR height=20>\r\n  <td>PC56</td>\r\n  <td>Lenovo</td>\r\n </TR>\r\n\
                 <!--EndFragment-->\r\n</TABLE>\r\n</body>\r\n</html>";
    let pasted = fragment(excel);
    assert!(pasted.starts_with("<table border=0") && pasted.ends_with("</table>"), "{pasted}");
    assert!(pasted.contains("<col width=64 span=2>") && pasted.contains("PC56"), "{pasted}");
    // A whole table between the markers, or cells of a table already closed, are taken as they are.
    let whole = "Version:0.9\r\n<html><body><!--StartFragment--><table><tr><td>a</td></tr></table><!--EndFragment--></body></html>";
    assert_eq!(fragment(whole), "<table><tr><td>a</td></tr></table>");
    let closed = "Version:0.9\r\n<table><tr><td>x</td></tr></table><!--StartFragment--><td>b</td><!--EndFragment-->";
    assert_eq!(fragment(closed), "<td>b</td>");
    let unclosed = "Version:0.9\r\n<table><!--StartFragment--><tr><td>c</td><td>d</td></tr><!--EndFragment-->";
    assert_eq!(fragment(unclosed), "<table><tr><td>c</td><td>d</td></tr></table>");
    // Rows of the table outside the markers were not copied, and stay out.
    let part = "Version:0.9\r\n<TABLE width=9><COL width=4><TR><td>outside</td></TR><!--StartFragment--><tr><td>picked</td><td>too</td></tr><!--EndFragment--><tr><td>after</td></tr></table>";
    assert_eq!(fragment(part), "<TABLE width=9><COL width=4><tr><td>picked</td><td>too</td></tr></table>");
    let text = "Version:0.9\r\n<table><tr><td><!--StartFragment-->only words<!--EndFragment--></td></tr></table>";
    assert_eq!(fragment(text), "only words");
}

#[test]
fn rows_handed_over_without_their_table_are_put_in_one() {
    // What Windows' reader gives for a range copied in Excel: the fragment alone.
    let rows = "\r\n <tr height=20>\r\n  <td class=xl65>PC55</td>\r\n  <td>HP ZBook</td>\r\n </tr>\r\n";
    assert_eq!(html_of(rows).as_deref(), Some(format!("<table>{rows}</table>").as_str()));
    assert_eq!(html_of("<TD>a</TD><TD>b</TD>").as_deref(), Some("<table><TD>a</TD><TD>b</TD></table>"));
    assert_eq!(html_of("<table><tr><td>a</td></tr></table>").as_deref(), Some("<table><tr><td>a</td></tr></table>"));
    assert_eq!(html_of("<p>tr</p>").as_deref(), Some("<p>tr</p>"));
    // A table inside a cell keeps the rows loose ones all the same.
    let nested = "<tr><td><table><tr><td>in</td></tr></table></td><td>b</td></tr>";
    assert_eq!(html_of(nested).as_deref(), Some(format!("<table>{nested}</table>").as_str()));
    assert_eq!(html_of(&format!("<td>{}</td>", "x".repeat(MAX_HTML))), None);
}

#[test]
fn fallback_html_is_reused_only_for_matching_text_and_cleared_on_mismatch() {
    let cached = FallbackHtml::default();
    cached.remember("A", "<b>A</b>");
    assert_eq!(cached.matching("A", false).as_deref(), Some("<b>A</b>"));
    assert_eq!(cached.matching("B", false), None);
    assert_eq!(cached.matching("A", false), None);
}

/// The same words copied in another program are that program's: the old formatting is not theirs.
#[test]
fn text_another_program_copied_since_is_pasted_as_it_is() {
    let cached = FallbackHtml::default();
    cached.remember("hello", "<b>hello</b>");
    assert_eq!(cached.matching("hello", true), None);
    assert_eq!(cached.matching("hello", false), None, "gone for good");
}

#[test]
fn native_html_offer_clears_cached_fallback_before_the_next_plain_text_match() {
    let cached = FallbackHtml::default();
    cached.remember("A", "<a href=\"https://old.example\"><b>A</b></a>");

    // Model observing a native HTML offer: it must invalidate the fallback, not merely
    // return the newly read HTML while leaving the old fallback available afterward.
    cached.clear();
    assert_eq!(cached.matching("A", false), None);
}

#[test]
fn replacing_cached_fallback_html_replaces_the_old_offer() {
    let cached = FallbackHtml::default();
    cached.remember("A", "<b>A</b>");
    cached.remember("B", "<i>B</i>");
    assert_eq!(cached.matching("B", false).as_deref(), Some("<i>B</i>"));
    assert_eq!(cached.matching("A", false), None);
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn wayland_text_fallback_recovers_when_the_rich_clipboard_is_unavailable() {
    let mut written = None;
    let result = finish_wayland_write(Err("no data-control clipboard".into()), "selected text", |text| {
        written = Some(text.to_string());
        Ok(())
    });
    assert_eq!(result, Ok(()));
    assert_eq!(written.as_deref(), Some("selected text"));
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn wayland_text_fallback_keeps_the_rich_clipboard_when_it_succeeds() {
    let mut tried = false;
    let result = finish_wayland_write(Ok(()), "text", |_| {
        tried = true;
        Err("fallback must not run".into())
    });
    assert_eq!(result, Ok(()));
    assert!(!tried);
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn wayland_text_fallback_preserves_both_failures() {
    let result = finish_wayland_write(Err("rich clipboard unavailable".into()), "text", |_| Err("no active seat".into()));
    assert_eq!(result, Err("rich clipboard unavailable; Wayland text fallback failed: no active seat".into()));
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn wayland_text_fallback_does_not_replace_an_empty_clipboard_with_empty_text() {
    let mut tried = false;
    let result = finish_wayland_write(Err("rich clipboard unavailable".into()), "", |_| {
        tried = true;
        Ok(())
    });
    assert_eq!(result, Err("rich clipboard unavailable".into()));
    assert!(!tried);
}

/// GNOME: `arboard` would succeed on XWayland's clipboard, so it must not be asked first (#2838).
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn without_data_control_the_copy_goes_to_the_wayland_device_and_not_to_x11() {
    let written = RefCell::new(None);
    let mut x11 = false;
    let native = |text: &str| {
        *written.borrow_mut() = Some(text.to_string());
        Ok(())
    };
    let result = wayland_write(true, "selected text", native, || {
        x11 = true;
        Ok(())
    });
    assert_eq!(result, (Ok(()), true));
    assert_eq!(written.borrow().as_deref(), Some("selected text"));
    assert!(!x11);
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn without_data_control_x11_still_takes_what_the_wayland_device_cannot() {
    assert_eq!(wayland_write(true, "text", |_| Err("no seat".into()), || Ok(())), (Ok(()), false));
    assert_eq!(wayland_write(true, "text", |_| Err("no seat".into()), || Err("no X11".into())), (Err("no seat; no X11".into()), false));
    // A picture's HTML has no text, and the device's writer takes text alone.
    assert_eq!(wayland_write(true, "", |_| Err("must not run".into()), || Ok(())), (Ok(()), false));
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn with_data_control_the_rich_clipboard_goes_first() {
    assert_eq!(wayland_write(false, "text", |_| Err("must not run".into()), || Ok(())), (Ok(()), false));
    assert_eq!(wayland_write(false, "text", |_| Ok(()), || Err("busy".into())), (Ok(()), true));
}

/// The real clipboard of the machine the test runs on: HTML put there comes back, and its
/// text is there for programs that take text. Run by hand, in each kind of session
/// (`WAYLAND_DISPLAY` unset for X11): `cargo test -p mailcraft clipboard -- --ignored`.
#[test]
#[ignore = "uses the system's clipboard"]
fn html_goes_on_the_system_clipboard_and_comes_back() {
    let board = Board::default();
    board.put("<ul><li>one<ul><li>two</li></ul></li></ul>", "- one\n   - two").unwrap();
    // Another clipboard of this program reads it through the system.
    let other = Board::default();
    assert_eq!(other.html().as_deref(), Some("<ul><li>one<ul><li>two</li></ul></li></ul>"));
    let text = arboard::Clipboard::new().unwrap().get_text().unwrap();
    assert_eq!(text, "- one\n   - two");
    // Text alone on the clipboard: no HTML to paste.
    arboard::Clipboard::new().unwrap().set_text("plain").unwrap();
    assert_eq!(other.html(), None);
}

/// #3128: the table the rows go back into is the one still open where they were copied, with its
/// columns alone: not one closed again in an earlier cell, nor a caption, nor what a comment or an
/// attribute says.
#[test]
fn copied_rows_go_into_the_table_open_around_them_without_the_rest_of_it() {
    let copied = |before: &str| {
        html_of(&format!("Version:0.9\r\n<html><body>{before}<!--StartFragment--><tr><td>picked</td><td>too</td></tr><!--EndFragment--></table>"))
            .unwrap()
    };
    let rows = "<tr><td>picked</td><td>too</td></tr></table>";
    let nested = "<table border=0><col width=64><tr><td><table><col width=9><tr><td>in</td></tr></table></td></tr>";
    assert_eq!(copied(nested), format!("<table border=0><col width=64>{rows}"));
    assert_eq!(copied("<table><!-- <tr> --><col width=5>"), format!("<table><col width=5>{rows}"));
    assert_eq!(copied("<table title=\"a > <tr>\"><col width=5>"), format!("<table title=\"a > <tr>\"><col width=5>{rows}"));
    assert_eq!(
        copied("<table><caption>Not copied</caption><colgroup><col width=5></colgroup>"),
        format!("<table><colgroup><col width=5></colgroup>{rows}")
    );
    // The text of a script or a style sheet holds no tags.
    let script = "<table><script>const sample = '<table bgcolor=red></b>';</SCRIPT ><style>/*<tr>*/</style><col width=5>";
    assert_eq!(copied(script), format!("<table><col width=5>{rows}"));
    assert!(!copied("<table bgcolor=red><script><table>").contains("script"));
    // Nor is what a template holds part of the page, however deep.
    let template = "<table bgcolor=blue><template><table bgcolor=red><template><col width=9></template><tr></template><col width=5>";
    assert_eq!(copied(template), format!("<table bgcolor=blue><col width=5>{rows}"));
    // In SVG or MathML it is no template, and hides nothing.
    let drawing = "<svg><template></svg><math><template></math><svg/><table bgcolor=blue><col width=5>";
    assert_eq!(copied(drawing), format!("<table bgcolor=blue><col width=5>{rows}"));
    assert_eq!(copied("<svg/><template><table bgcolor=red></template><table bgcolor=blue>"), format!("<table bgcolor=blue>{rows}"));
    // One that never ends: the rows in a table of their own.
    for broken in ["<table", "<table title=\"x>", "<!-- <table>", "a < b"] {
        assert!(!copied(broken).contains("Version"), "{broken}");
    }
    // A name that only begins like a row's is no row.
    for other in ["<track src=x>", "<tr-x>a</tr-x>", "<thing>a</thing>", "<colour>a</colour>"] {
        assert_eq!(html_of(other).as_deref(), Some(other));
    }
    assert_eq!(html_of("<TR\n><td>a</td><td>b</td></TR>").as_deref(), Some("<table><TR\n><td>a</td><td>b</td></TR></table>"));
    // Rows as large as is taken aren't lost for want of room for the table around them.
    let most = format!("<td><td>{}", "x".repeat(MAX_HTML - 8));
    assert_eq!(html_of(&most).as_deref(), Some(most.as_str()));
}

/// #3249: one cell is handed on as it came, so that it is pasted as text in the line; when the header
/// came with it, in its own table, marked as one cell.
#[test]
fn one_cell_copied_on_windows_is_told_from_a_range() {
    for cell in [
        "\r\n  <td height=20 class=xl65>PC55</td>\r\n",
        "\r\n <col width=64>\r\n <tr height=20>\r\n  <td height=20>PC55</td>\r\n </tr>\r\n",
        "<TR><TH>one<br>\r\n two</TH></TR>",
        "<tr><td colspan=2 rowspan=2>merged</td></tr><tr></tr>",
        "<td></td>",
        "<td>never closed",
        "<!-- <td> --><td title=\"<td>\">a</td>",
        "<td><table><tr><td>in</td><td>it</td></tr></table></td>",
    ] {
        assert_eq!(html_of(cell).as_deref(), Some(cell));
        let whole = format!(
            "Version:1.0\r\n<html><body>\r\n<table border=0 width=64>\r\n<!--StartFragment-->{cell}<!--EndFragment-->\r\n</table></body></html>"
        );
        assert_eq!(html_of(&whole).as_deref(), Some(format!("{COPIED_CELL_MARK}<table border=0 width=64>{cell}</table>").as_str()));
    }
    // Two cells, whichever way they lie and whatever is in them.
    for cells in
        ["<td>a</td><td></td>", "<tr><td>a</td></tr><tr><td>b</td></tr>", "<td><table><tr><td>in</td></tr></table></td><td>b</td>", "<td>a<td>b"]
    {
        assert_eq!(html_of(cells).as_deref(), Some(format!("<table>{cells}</table>").as_str()));
    }
}

/// #3249: one cell that comes with the table around it is read inside that table and only then taken
/// out of it: it keeps the look the table gives it, and what a hidden table left out stays out.
#[test]
fn one_cell_is_read_in_its_own_table_before_it_is_taken_out_of_it() {
    use mailcraft_mime_model::rich::from_html_for_compose;
    let pasted = |table: &str, cell: &str| {
        let whole = format!(
            "Version:1.0\r\n<html><body>\r\n<{table}>\r\n<col width=64>\r\n<!--StartFragment-->{cell}<!--EndFragment-->\r\n</table></body></html>"
        );
        from_html_for_compose(&html_of(&whole).unwrap())
    };
    for cell in ["<tr><td align=right>A1</td></tr>", "<td>A1</td>", "<col width=9><tr><th>A1</th></tr>", "<!-- c -->\r\n<td>A1</td>"] {
        let shown = pasted("table style=\"color:#ff0000\"", cell);
        assert_eq!(shown.text(), "A1", "{cell}");
        assert!(shown.paragraphs().iter().flat_map(|p| &p.runs).all(|run| run.table.is_none()), "{cell}");
        assert!(shown.all(0, 2, |style| style.color.as_deref() == Some("#ff0000")).unwrap(), "{cell}");
        for hidden in ["hidden", "style=\"display:none\"", "style=\"visibility:hidden\"", "style=\"font-size:0\""] {
            let left_out = pasted(&format!("table {hidden}"), cell);
            assert!(left_out.is_empty(), "{hidden} {cell}: {left_out:?}");
        }
    }
}

/// Only a clear answer is kept: one failed connection at the first copy left GNOME on the old way
/// for as long as the window was open.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn a_probe_that_could_not_tell_is_no_answer() {
    use wl_clipboard_rs::utils::PrimarySelectionCheckError as Failed;
    let lost = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
    assert_eq!(data_control_of(Err(Failed::SocketOpenError(lost))), None);
    assert_eq!(data_control_of(Err(Failed::NoSeats)), None);
    assert_eq!(data_control_of(Err(Failed::MissingProtocol)), Some(false));
    assert_eq!(data_control_of(Ok(false)), Some(true), "the protocol is there, with or without a primary selection");
    assert_eq!(data_control_of(Ok(true)), Some(true));
}

// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::{parse_list, problems, reads};

#[test]
fn reads_are_told_from_writes_calls_names_and_comments() {
    let code = "let a = &m.body.text;\n\
        if self.body.text.is_empty() || body.text == x {}\n\
        m.body.text = String::new();\n\
        let r = c.body.text();\n\
        let s = m.body.text_hash;\n\
        let t = nobody.text;\n\
        // m.body.text in a comment\n\
        let u = m.body.text.len(); // and m.body.text after\n";
    assert_eq!(reads(code), 4);
    assert_eq!(reads(""), 0);
}

#[test]
fn strings_comments_and_line_breaks_neither_hide_a_read_nor_make_one() {
    // A URL in a string doesn't hide what follows it; a string or a block comment isn't a read.
    assert_eq!(reads("let u = \"https://example.org\"; let t = &m.body.text;"), 1);
    assert_eq!(reads("let s = \"m.body.text\"; /* m.body.text */ /* a /* nested */ m.body.text */"), 0);
    assert_eq!(reads("let s = r#\"m.body.text \"quoted\"\"#; let c = '\"'; let t = m.body.text;"), 1);
    // Spaces and line breaks around the dot.
    assert_eq!(reads("let t = &m.body . text;"), 1);
    assert_eq!(reads("let t = m\n    .body\n    .text\n    .clone();"), 1);
    assert_eq!(reads("m.body\n    .text = String::new();\nc.body\n    .text ()"), 0);
    // A lifetime is not a character literal.
    assert_eq!(reads("fn f<'a>(m: &'a Message) -> &'a str { &m.body.text }"), 1);
}

#[test]
fn a_file_reads_as_often_as_listed() {
    let list = "# why\ncrates/a.rs 2  # storage\n\ncrates/b.rs 1 # sizes\n";
    let listed = parse_list(super::LIST, list).unwrap();
    assert_eq!(listed, vec![("crates/a.rs", 2), ("crates/b.rs", 1)]);
    assert!(problems(&[("crates/a.rs".into(), 2), ("crates/b.rs".into(), 1)], &listed).is_empty());
    // A new reader, one more read, one fewer, one gone: each is said.
    let found = vec![("crates/a.rs".into(), 3), ("crates/c.rs".into(), 1)];
    let said = problems(&found, &listed);
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said.iter().any(|p| p.contains("crates/c.rs") && p.contains("not listed")));
    assert!(said.iter().any(|p| p.contains("crates/a.rs") && p.contains("2 listed")));
    assert!(said.iter().any(|p| p.contains("crates/b.rs") && p.contains("take it off")));
    assert!(problems(&[("crates/a.rs".into(), 1), ("crates/b.rs".into(), 1)], &listed)[0].contains("lower the count"));
    assert!(parse_list(super::LIST, "crates/a.rs\n").is_err() && parse_list(super::LIST, "crates/a.rs two\n").is_err());
}

#[test]
fn the_ways_around_a_field_read_count_too() {
    assert_eq!(reads("let Body { text, .. } = &m.body;"), 2, "taken apart, and bound whole");
    assert_eq!(reads("let x = &m.body;\nlet t = x.text;"), 1);
    assert_eq!(reads("let t = m.body.clone().text;"), 1);
    assert_eq!(reads("let t = m.body .clone ().text;"), 1);
    assert_eq!(reads("let b = s.content(id, Part::Text)?;"), 1);
    assert_eq!(reads("m.body = mailcraft_model::Body { text: t, html: None };"), 1, "a body made counts");
    assert_eq!(reads("let m = Message { body: ::mailcraft_model::Body { text: t, html: None }, ..m };"), 1, "made, once");
    assert_eq!(reads("let m = Message { body: mailcraft_model::Body { text: t, html: None }, ..m };"), 1, "made, once");
    // Not these: a longer name, a draft's rich body, a field of another name, stringify.
    assert_eq!(reads("let r = RichBody { x }; let p = Part::TextPlain; let b = c.body.plain(); let h = m.body.html;"), 0);
    assert_eq!(reads("let s = stringify!(m.body.text); let t = stringify![Body { text }];"), 0);
    assert_eq!(reads("let s = stringify!(m.body.text); let t = m.body.text;"), 1);
    assert_eq!(reads("let s = std::stringify!(m.body.text);"), 0);
    assert_eq!(reads("log_stringify!(&m.body.text);"), 1, "a macro of another name runs what it is given");
    assert_eq!(reads("let b = s.content(id, Part :: Text)?;"), 1);
    // Passed whole, taken whole, typed, matched, given to a field, a raw name, in parentheses.
    for code in [
        "fn f(b: &Body) -> &str { &b.x }",
        "let b = std::mem::take(&mut m.body);",
        "let Message { body: b, .. } = m;",
        "let t = (m.body).text;",
        "let t = m.body.r#text;",
        "f(&m.body);",
        "match &m.body { _ => {} }",
        "let b = Some(&m.body);",
        "let b = m.body.to_owned();",
        "fn g() -> Body { todo() }",
        "consume(m.body);",
        "consume(\n    m.body,\n);",
        "let b = m.body.into();",
        "let b = m.body.as_ref();",
    ] {
        assert!(reads(code) >= 1, "{code}");
    }
    // Not these: another field read, a body's HTML, a path, a type of a longer name.
    assert_eq!(reads("let h = m.body.html; let t = mailcraft_model::body::x; let r: RichBody = y;"), 0);
}

/// What the fourth review found slipping by (GHSA-xh67-66vf-wmp6): a body given in a list, a
/// tuple, a macro, a block or a cast; the shorthand field; the type by its path; any owner's name.
#[test]
fn a_body_given_whole_anywhere_counts() {
    for code in [
        "f(x, &m.body);",
        "f(x, m.body);",
        "let v = vec![m.body];",
        "let j = json!({\"b\": m.body});",
        "let b = { &m.body };",
        "let p = &m.body as *const _;",
        "let t = (1, m.body);",
        "let Message { body, .. } = m;",
        "let Message { id, body } = m;",
        "fn f(b: &mailcraft_model::Body) {}",
        "fn f(b: &crate :: Body) {}",
        "write(&reply.body);",
        "send(answer.body);",
        "fn raw<'a>(b: &'a mailcraft_model::Body) -> &'a str { x }",
        "fn raw<'a>(b: &'a mut Body) {}",
        "type B = mailcraft_model::Body;",
        "pub(crate) type B = Body;",
        "use mailcraft_model::Body as B;",
        "use mailcraft_model::{Body as B, Message};",
        "let m = Message { body: std::convert::identity::<Body>(b), ..Default::default() };",
        "let m = Message { body: Some(b).unwrap_or_default(), ..Default::default() };",
    ] {
        assert!(reads(code) >= 1, "{code}");
    }
    // Not these: a body's HTML, a field named longer, another struct's body, a path not a type.
    for code in [
        "let h = m.body.html;",
        "let Message { body_html, .. } = m;",
        "let Request { body, .. } = r;",
        "let t = mailcraft_model::Body::default;",
        "let h = ui.text_style_height(&egui::TextStyle::Body);",
        "type B = mailcraft_model::Body::Kind;",
        "let subtype = TextStyle::Body;",
        "use egui::TextStyle::Body as Paragraph;",
        "use egui::{TextStyle::Body as Paragraph};",
        "fn f(w: &When::Body) {}",
        "let b = m.body_size;",
        "let Message { html: m.body.html, .. } = m;",
        "let m = Message { subject: words(body, \"x\"), ..Default::default() };",
    ] {
        assert_eq!(reads(code), 0, "{code}");
    }
}

/// What the sixth review found slipping by (GHSA-xh67-66vf-wmp6): a body bound by reference or to
/// change out of a `Message { … }`, and the type inside another (a generic's argument, an
/// associated type, a tuple, an array).
#[test]
fn a_body_bound_by_reference_or_inside_another_type_counts() {
    for code in [
        "let Message { ref body, .. } = *m; once(body).map(|b| x(b));",
        "let Message { mut body, .. } = m; take(&mut body);",
        "let Message { ref mut body, .. } = m;",
        "let Message { id, ref body } = m;",
        "fn f(b: impl Deref<Target = Body>) -> usize { 1 }",
        "fn f(b: impl Deref<Target=mailcraft_model::Body>) {}",
        "let v: Vec<Body> = w;",
        "let o: Option<mailcraft_model::Body> = w;",
        "let h: HashMap<Id, Body> = w;",
        "let t: (u8, Body) = w;",
        "let a: [Body; 2] = w;",
        "fn f(b: Box<dyn AsRef<crate::Body>>) {}",
    ] {
        assert!(reads(code) >= 1, "{code}");
    }
    for code in [
        "let Message { refbody, .. } = m;",
        "let Request { ref body, .. } = r;",
        "let v: Vec<TextStyle::Body> = w;",
        "let v: Vec<RichBody> = w;",
        "let b = (mailcraft_model::Body::default)();",
        "if a <= b && c == d {}",
    ] {
        assert_eq!(reads(code), 0, "{code}");
    }
}

#[test]
fn a_body_brought_in_among_other_names_is_not_a_read() {
    for code in [
        "use mailcraft_model::{Address, Body, Message};",
        "pub use message::{Address, Attachment, Body, FlagStatus};",
        "pub(crate) use m::{A,\n    Body,\n    C};",
    ] {
        assert_eq!(reads(code), 0, "{code}");
    }
    assert_eq!(reads("pub(crate) fn f(v: Vec<Body>) {}"), 1);
}

#[test]
fn where_the_body_type_is_read_inside_another() {
    assert_eq!(reads("mod tests {\n    use crate::{Address, Body};\n}"), 0);
    assert_eq!(reads("fn f() { x } use a::{Body, C};"), 0);
    assert_eq!(reads("let h: HashMap<Body, u8> = w;"), 1);
}

#[test]
fn a_variant_named_body_is_not_the_type() {
    assert_eq!(reads("pub enum Field {\n    Subject,\n    Body,\n    Html,\n}"), 0);
    assert_eq!(reads("enum Zone { Header, Body }"), 0);
    assert_eq!(reads("enum Wrap { A(u8), B(Body) }"), 1, "a variant holding one");
    assert_eq!(reads("enum Wrap { A(u8, Body, u8) }"), 1, "among others");
    assert_eq!(reads("enum Wrap { A(u8), Body, C }"), 0);
}

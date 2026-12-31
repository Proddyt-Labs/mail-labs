// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Superscript and subscript in a received message stand above and below their line, as Word and a
//! browser draw them, and make no line taller. The messages are made up.

use egui::Color32;

use super::super::layout::{ItemKind, Laid};
use super::{copy_of, find, html_message, in_frame, lay_out};

/// A character as it is laid out: its baseline, the top of its line and how tall that line is
/// (all from the top of the text), and its font's height.
struct Drawn {
    c: char,
    baseline: f32,
    line_top: f32,
    line: f32,
    font: f32,
}

fn laid(ctx: &egui::Context, html: &str, width: f32) -> Laid {
    lay_out(ctx, &html_message(0, ("A", "a@example.org"), "Raised", html), width)
}

/// The characters of the text that starts with `start`, as laid out.
fn drawn(ctx: &egui::Context, laid: &Laid, start: &str) -> Vec<Drawn> {
    let ItemKind::Text(text) = &find(laid, start).kind else { panic!("{start:?} is not text") };
    let galley = ctx.fonts_mut(|f| f.layout_job((*text.job).clone()));
    galley
        .rows
        .iter()
        .flat_map(|row| {
            row.glyphs.iter().map(|g| Drawn { c: g.chr, baseline: row.pos.y + g.pos.y, line_top: row.pos.y, line: row.height(), font: g.font_height })
        })
        .collect()
}

fn of(drawn: &[Drawn], c: char) -> &Drawn {
    drawn.iter().find(|d| d.c == c).unwrap_or_else(|| panic!("no {c:?}"))
}

#[test]
fn superscript_stands_above_its_line_and_subscript_below_it() {
    in_frame(false, |ctx| {
        for (html, start) in [
            ("<p>Xe 5<sup>th</sup></p><p>Hz<sub>2</sub>O</p>", ["Xe", "Hz"]),
            ("<div style='font-size:15px'>Xe 5<sup>th</sup></div><div style='font-size:15px'>Hz<sub>2</sub>O</div>", ["Xe", "Hz"]),
            ("<h1>Xe 5<sup>th</sup></h1><h1>Hz<sub>2</sub>O</h1>", ["Xe", "Hz"]),
            (
                "<style>.up{vertical-align:super;font-size:70%}</style><p>Xe 5<span class='up'>th</span></p>\
                 <p>Hz<span style='vertical-align:sub;font-size:smaller'>2</span>O</p>",
                ["Xe", "Hz"],
            ),
            // One raised further inside another, as small as it.
            ("<p>Xe 5<sup>t<sup>h</sup></sup></p><p>Hz<sub>2</sub>O</p>", ["Xe", "Hz"]),
        ] {
            let laid = laid(ctx, html, 600.0);
            let up = drawn(ctx, &laid, start[0]);
            let (main, raised) = (of(&up, '5'), of(&up, 't'));
            // About a third of the size of the text it stands in, whose font is about 1.3 of it tall.
            let share = (main.baseline - raised.baseline) / main.font;
            assert!((0.17..0.36).contains(&share), "{html}: raised by {share} of the font's height");
            assert!(raised.font < main.font * 0.9, "{html}: smaller");
            assert!(raised.baseline - raised.line_top > raised.font * 0.45, "{html}: inside its line");
            let down = drawn(ctx, &laid, start[1]);
            let (main, lowered) = (of(&down, 'H'), of(&down, '2'));
            let share = (lowered.baseline - main.baseline) / main.font;
            assert!((0.05..0.25).contains(&share), "{html}: lowered by {share} of the font's height");
            assert!(lowered.baseline <= lowered.line_top + lowered.line, "{html}: inside its line");
            assert_eq!(copy_of(&laid).replace("\n\n", "\n"), "Xe 5th\nHz2O", "{html}");
        }
    });
}

#[test]
fn a_raised_text_makes_no_line_taller() {
    in_frame(false, |ctx| {
        let filler = "words that go on until the line wraps ".repeat(4);
        for style in ["", "font-size:15px", "font-size:32px", "line-height:1", "line-height:2", "font-size:11px;line-height:100%"] {
            let height = |inner: &str| {
                let html = format!("<div style='{style}'>Xe {filler}{inner} {filler}</div>");
                let laid = laid(ctx, &html, 300.0);
                find(&laid, "Xe").rect.height()
            };
            let plain = height("5th H2O");
            assert_eq!(height("5<sup>th</sup> H<sub>2</sub>O"), plain, "{style}");
            assert_eq!(height("5<sup>t<sup>h</sup></sup> H<sub>2<sub>x</sub></sub>O"), plain, "{style}: nested");
        }
    });
}

/// In a line with larger text in it, and where the raised text wraps to the next line.
#[test]
fn a_raised_text_is_placed_by_the_text_beside_it() {
    in_frame(false, |ctx| {
        let laid = laid(ctx, "<p>Xe <span style='font-size:36px'>B</span> 5<sup>th</sup></p>", 600.0);
        let all = drawn(ctx, &laid, "Xe");
        let (main, raised) = (of(&all, '5'), of(&all, 't'));
        let share = (main.baseline - raised.baseline) / main.font;
        assert!((0.17..0.36).contains(&share), "{share}");
        // A long raised text goes on over several lines; each has the height it had.
        let long = "raised words ".repeat(30);
        let one = self::laid(ctx, &format!("<p>Xe 5<sup>{long}</sup> end</p>"), 200.0);
        let all = drawn(ctx, &one, "Xe");
        assert!(all.iter().map(|d| d.line_top as i32).collect::<std::collections::BTreeSet<_>>().len() > 4, "it wraps");
        for d in &all {
            assert!(d.baseline > d.line_top && d.baseline <= d.line_top + d.line, "{:?} stays in its line", d.c);
        }
    });
}

/// Whatever a message asks for, the text stays inside its line.
#[test]
fn a_hostile_rise_stays_in_the_line() {
    in_frame(false, |ctx| {
        let deep = format!("<p>Xe {}deep{}</p>", "<sup>".repeat(60), "</sup>".repeat(60));
        let far = |v: &str| format!("<p>Xe <span style='vertical-align:{v}'>deep</span></p>");
        for html in [deep, far("9999px"), far("-9999px"), far("1e38em"), far("-1e39%"), far("NaNpx"), far("calc(1px + 9em)")] {
            let laid = laid(ctx, &html, 600.0);
            for d in drawn(ctx, &laid, "Xe") {
                assert!(d.baseline > d.line_top && d.baseline <= d.line_top + d.line, "{html}: {:?}", d.c);
                assert!(d.line < 40.0, "{html}");
            }
        }
    });
}

/// The line under a link goes on under its superscript, and a highlight behind it is one box.
#[test]
fn a_line_and_a_highlight_go_on_through_raised_text() {
    in_frame(false, |ctx| {
        let html = "<p>Xe <a href='https://example.org'>5<sup>th</sup></a></p>\
                    <p>Ya <span style='background-color:#ffff00;text-decoration:underline'>5<sup>th</sup></span></p>";
        let laid = laid(ctx, html, 600.0);
        let ItemKind::Text(text) = &find(&laid, "Xe").kind else { panic!() };
        let galley = ctx.fonts_mut(|f| f.layout_job((*text.job).clone()));
        let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("raised link"));
        super::super::view::paint_link_underlines(&ctx.layer_painter(layer), egui::Pos2::ZERO, &galley, &text.links);
        let ys: Vec<f32> = ctx.graphics(|graphics| {
            let entries = graphics.get(layer).unwrap().all_entries();
            entries.filter_map(|e| if let egui::Shape::LineSegment { points, .. } = &e.shape { Some(points[0].y) } else { None }).collect()
        });
        assert!(!ys.is_empty() && ys.iter().all(|y| (y - ys[0]).abs() < 0.01), "one line: {ys:?}");
        // What is behind the raised text is not left to egui, which would draw it where the text is.
        let ItemKind::Text(text) = &find(&laid, "Ya").kind else { panic!() };
        let raised = text.job.sections.last().unwrap();
        assert_eq!(raised.format.background, Color32::TRANSPARENT);
        assert!(raised.format.underline.is_empty());
    });
}

/// The heights of the lines, and where each starts and ends, that `paint` paints.
fn painted(ctx: &egui::Context, name: &str, paint: impl FnOnce(&egui::Painter)) -> Vec<[egui::Pos2; 2]> {
    let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique(name));
    paint(&ctx.layer_painter(layer));
    ctx.graphics(|graphics| {
        let entries = graphics.get(layer).unwrap().all_entries();
        entries.filter_map(|e| if let egui::Shape::LineSegment { points, .. } = &e.shape { Some(*points) } else { None }).collect()
    })
}

/// A raised text that looks as the one before it is a section of its own once it is raised, with no
/// kerning between the two: its underline is where it is drawn then.
#[test]
fn an_underline_is_where_the_raised_text_is_drawn() {
    in_frame(false, |ctx| {
        let laid = laid(ctx, "<p><u style='font-size:40px'>A<span style='vertical-align:super'>V</span>A</u></p>", 600.0);
        let ItemKind::Text(text) = &find(&laid, "AVA").kind else { panic!() };
        let galley = ctx.fonts_mut(|f| f.layout_job((*text.job).clone()));
        let raised = &galley.rows[0].glyphs[1];
        let lines = painted(ctx, "kerned", |painter| text.raised.paint_over(painter, egui::Pos2::ZERO));
        assert_eq!(lines.len(), 1);
        assert!((lines[0][0].x - raised.pos.x).abs() < 0.01 && (lines[0][1].x - raised.max_x()).abs() < 0.01, "{lines:?} {raised:?}");
    });
}

/// A part of a link with no line of its own doesn't move the line of the parts beside it.
#[test]
fn a_subscript_without_a_line_leaves_the_lines_beside_it() {
    in_frame(false, |ctx| {
        let heights = |inner: &str, name: &str| -> Vec<f32> {
            let html = format!("<p>Xe <a href='https://example.org' style='text-decoration:none'><u>H</u>{inner}<u>O</u></a></p>");
            let laid = laid(ctx, &html, 600.0);
            let ItemKind::Text(text) = &find(&laid, "Xe").kind else { panic!() };
            let galley = ctx.fonts_mut(|f| f.layout_job((*text.job).clone()));
            painted(ctx, name, |painter| super::super::view::paint_link_underlines(painter, egui::Pos2::ZERO, &galley, &text.links))
                .iter()
                .map(|line| line[0].y)
                .collect()
        };
        let plain = heights("2", "plain");
        assert_eq!(plain.len(), 2);
        assert_eq!(heights("<sub>2</sub>", "lowered"), plain);
    });
}

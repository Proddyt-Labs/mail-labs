// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Placing raised sections in a job laid out with egui's own line heights, as the composer has them.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, Context, Galley};
use mailcraft_model::rich::Raised;

use crate::raised::{Marks, lay_again, rise, split};
use crate::theme::regular;

fn in_pass(read: impl FnOnce(&Context)) {
    let ctx = Context::default();
    crate::theme::install_fonts_with(&ctx, &crate::theme::SystemFont::none());
    ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    let mut read = Some(read);
    ctx.run_ui(egui::RawInput::default(), |ui| {
        if let Some(read) = read.take() {
            read(ui.ctx());
        }
    })
    .drop_without_applying_deltas();
}

fn job(parts: &[(&str, f32)], wrap: f32) -> LayoutJob {
    let mut job = LayoutJob { wrap: TextWrapping { max_width: wrap, ..Default::default() }, ..Default::default() };
    for (text, size) in parts {
        job.append(text, 0.0, TextFormat { font_id: regular(*size), color: Color32::BLACK, ..Default::default() });
    }
    job
}

/// `job` as it would be with nothing raised, and with `rises`.
fn both(ctx: &Context, mut job: LayoutJob, rises: &[(usize, i8)], marks: Option<&mut Marks>) -> [Arc<Galley>; 2] {
    let pieces = split(&mut job, rises);
    ctx.fonts_mut(|f| {
        let flat = f.layout_job(job);
        let raised = pieces.map_or_else(|| Arc::clone(&flat), |pieces| lay_again(f, &flat, &pieces, marks));
        [flat, raised]
    })
}

/// Each character with the baseline it is drawn at.
fn baselines(galley: &Galley) -> Vec<(char, f32)> {
    galley.rows.iter().flat_map(|row| row.glyphs.iter().map(move |g| (g.chr, row.pos.y + g.pos.y))).collect()
}

#[test]
fn a_composed_superscript_is_raised_and_nothing_else_moves() {
    in_pass(|ctx| {
        let parts = [("the 5", 14.0), ("th", 10.0), (" and H", 14.0), ("2", 10.0), ("O and on it goes, line after line", 14.0)];
        let rises = [(5, 0), (2, rise(Some(Raised::Super))), (6, 0), (1, rise(Some(Raised::Sub))), (32, 0)];
        let [flat, raised] = both(ctx, job(&parts, 120.0), &rises, None);
        assert_eq!(raised.rows.len(), flat.rows.len());
        assert_eq!(raised.size(), flat.size());
        assert_eq!(raised.job.text, flat.job.text);
        let (before, after) = (baselines(&flat), baselines(&raised));
        let five = after.iter().find(|(c, _)| *c == '5').unwrap().1;
        for (i, ((c, was), (_, is))) in before.iter().zip(&after).enumerate() {
            match i {
                5 | 6 => assert!((3.0..6.0).contains(&(five - is)), "{c}: {is} of {five}"),
                13 => assert!(is > was || (is - was).abs() < 2.0, "{c}"),
                _ => assert_eq!(was, is, "{c} stays"),
            }
        }
    });
}

/// Numbers that don't belong to the job, a job with nothing in it, and raised text alone.
#[test]
fn what_cannot_be_placed_is_left_as_it_is() {
    in_pass(|ctx| {
        for (parts, rises) in [
            (vec![], vec![(1, 33)]),
            (vec![("alone", 10.0)], vec![(5, 33)]),
            (vec![("a", 14.0), ("b", 10.0)], vec![(1, 0), (0, 33), (1, 0), (usize::MAX, 33)]),
            // Raised text larger than its line gives the line its height.
            (vec![("a", 14.0), ("b", 30.0)], vec![(1, 0), (1, 33)]),
            (vec![("", 14.0), ("b", 10.0)], vec![(0, 0), (1, -20)]),
        ] {
            let [flat, raised] = both(ctx, job(&parts, 200.0), &rises, None);
            assert_eq!(baselines(&raised), baselines(&flat), "{parts:?}");
        }
    });
}

/// The line under a text goes on under its superscript, and moves with its row when the paragraph is
/// centred.
#[test]
fn an_underline_goes_on_through_and_moves_with_its_row() {
    in_pass(|ctx| {
        let mut one = job(&[("the 5", 14.0), ("th", 10.0)], 200.0);
        for section in &mut one.sections {
            section.format.underline = egui::Stroke::new(1.0, Color32::BLACK);
        }
        let mut marks = Marks::default();
        let [flat, raised] = both(ctx, one, &[(5, 0), (2, 33)], Some(&mut marks));
        assert!(raised.job.sections[1].format.underline.is_empty() && !raised.job.sections[0].format.underline.is_empty());
        let drawn = |marks: &Marks, name: &str| {
            let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique(name));
            marks.paint_over(&ctx.layer_painter(layer), egui::Pos2::ZERO);
            ctx.graphics(|g| {
                let shape = g.get(layer).unwrap().all_entries().next().unwrap().shape.clone();
                let egui::Shape::LineSegment { points, .. } = shape else { panic!("{shape:?}") };
                points
            })
        };
        let before = drawn(&marks, "before");
        assert!((before[0].x - flat.rows[0].glyphs[5].pos.x).abs() < 0.01 && before[1].x > before[0].x, "{before:?}");
        marks.shift(&[30.0]);
        assert_eq!(drawn(&marks, "after"), before.map(|p| p + egui::vec2(30.0, 0.0)));
    });
}

/// egui makes one section of neighbours that look the same: text as small as its superscript, and a
/// superscript in a superscript that is as small as the one it is in.
#[test]
fn text_as_small_as_its_superscript_is_told_apart_from_it() {
    in_pass(|ctx| {
        let one = job(&[("x", 10.0), ("n", 10.0), ("m", 10.0), (" end", 10.0)], 200.0);
        assert_eq!(one.sections.len(), 1);
        let [flat, raised] = both(ctx, one, &[(1, 0), (1, 20), (1, 33), (4, 0)], None);
        assert_eq!(raised.size(), flat.size());
        let at: Vec<f32> = baselines(&raised).iter().map(|(_, y)| *y).collect();
        assert!(at[1] < at[0] && at[2] < at[1] && at[3] == at[0], "{at:?}");
    });
}

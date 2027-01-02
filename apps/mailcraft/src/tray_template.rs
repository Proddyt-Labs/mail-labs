// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The macOS menu bar icon: a one-colour envelope drawn in code. The menu bar recolours a template
//! image from its alpha alone, so every pixel is black and only the alpha carries the artwork.

/// Pixels per side. macOS shows the icon at half this size in points.
pub const SIDE: u32 = 36;

const STROKE: f32 = 2.6;
const DOT_CENTER: (f32, f32) = (28.5, 8.5);
const DOT_RADIUS: f32 = 4.5;
const GAP_RADIUS: f32 = 7.5;

fn coverage(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// Distance from `p` to the outline of a rounded box with half sizes `half` and corner `radius`.
fn outline_distance(p: (f32, f32), center: (f32, f32), half: (f32, f32), radius: f32) -> f32 {
    let qx = (p.0 - center.0).abs() - half.0 + radius;
    let qy = (p.1 - center.1).abs() - half.1 + radius;
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    (outside + inside - radius).abs()
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

fn glyph_alpha(p: (f32, f32)) -> f32 {
    let half_stroke = STROKE / 2.0;
    let body = coverage(outline_distance(p, (18.0, 19.0), (15.0, 10.5), 3.5) - half_stroke);
    let left = coverage(segment_distance(p, (4.5, 9.5), (18.0, 20.0)) - half_stroke);
    let right = coverage(segment_distance(p, (31.5, 9.5), (18.0, 20.0)) - half_stroke);
    body.max(left).max(right)
}

fn pixel_alpha(p: (f32, f32), badged: bool) -> f32 {
    let glyph = glyph_alpha(p);
    if !badged {
        return glyph;
    }
    let distance = (p.0 - DOT_CENTER.0).hypot(p.1 - DOT_CENTER.1);
    let clear = 1.0 - coverage(distance - GAP_RADIUS);
    let dot = coverage(distance - DOT_RADIUS);
    (glyph * clear).max(dot)
}

fn draw(badged: bool) -> egui::IconData {
    let mut rgba = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let alpha = pixel_alpha((x as f32 + 0.5, y as f32 + 0.5), badged);
            rgba.extend_from_slice(&[0, 0, 0, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8]);
        }
    }
    egui::IconData { rgba, width: SIDE, height: SIDE }
}

/// The plain and the unread menu bar icons. Unread adds a dot at the top right with a clear ring
/// around it, so one colour is enough.
pub fn template_icons() -> [egui::IconData; 2] {
    [draw(false), draw(true)]
}

#[cfg(test)]
#[path = "tray_template_tests.rs"]
mod tests;

//! The road ahead as a ribbon in perspective: the next metres of MyWhoosh's road, raised by
//! their height and coloured by grade, with a mesh of lines to read distance and slope.
use crate::MUTED;
use bike_session::bike_terrain::{RoadAhead, STEP_M};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, epaint::Mesh, pos2};

/// Lanes of the mesh across the road, from the left edge (-1) to the right edge (1).
const LANES: [f32; 5] = [-1.0, -0.5, 0.0, 0.5, 1.0];
/// The eye sits this share of the length before the near end; smaller looks deeper.
const DEPTH: f64 = 0.5;
/// The steepest view: a rise of this share of the length fills the height. Gentler roads are
/// not exaggerated beyond it.
const MIN_RELIEF: f64 = 0.05;
/// Width of the ground grid beside the road, in road half-widths.
const GROUND: f32 = 1.9;
/// Room for the text line at the top, in points.
const TEXT_ROOM: f32 = 16.0;
const BACKGROUND: Color32 = Color32::from_rgb(0x14, 0x16, 0x1a);

/// Colour for a grade in percent: blue down, green flat, yellow to red up, purple when steep.
pub fn grade_color(grade: f64) -> Color32 {
    const STOPS: [(f64, [u8; 3]); 8] = [
        (-6.0, [59, 130, 246]),
        (-2.0, [56, 189, 248]),
        (0.0, [46, 196, 143]),
        (2.0, [163, 230, 53]),
        (4.0, [242, 177, 52]),
        (7.0, [249, 115, 22]),
        (10.0, [239, 68, 68]),
        (14.0, [168, 85, 247]),
    ];
    let rgb = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
    match STOPS.iter().position(|(g, _)| grade < *g) {
        Some(0) => rgb(STOPS[0].1),
        None => rgb(STOPS[STOPS.len() - 1].1),
        Some(i) => {
            let ((g0, c0), (g1, c1)) = (STOPS[i - 1], STOPS[i]);
            let t = ((grade - g0) / (g1 - g0)) as f32;
            rgb(c0).lerp_to_gamma(rgb(c1), t)
        }
    }
}

/// Perspective from just above the road, looking along it.
struct Camera {
    rect: Rect,
    /// Depth offset in metres: the near end sits this far in front of the eye.
    near_m: f64,
    horizon: f32,
    ground: f32,
    half_width: f32,
    /// Points per metre of height at the near end.
    height_scale: f32,
}

impl Camera {
    /// Size of things at `z` metres ahead relative to the near end.
    fn shrink(&self, z: f64) -> f32 {
        (self.near_m / (self.near_m + z)) as f32
    }

    fn point(&self, z: f64, lane: f32, height_m: f64) -> Pos2 {
        let p = self.shrink(z);
        let flat = self.horizon + (self.ground - self.horizon) * p;
        pos2(
            self.rect.center().x + lane * self.half_width * p,
            flat - height_m as f32 * self.height_scale * p,
        )
    }
}

/// Distance between cross lines for a view of `length_m`.
fn grid_m(length_m: f64) -> f64 {
    match length_m {
        l if l <= 120.0 => 10.0,
        l if l <= 250.0 => 25.0,
        _ => 50.0,
    }
}

/// Draw the road ahead in a strip `height` points tall across the available width.
pub fn view(ui: &mut egui::Ui, ahead: Option<&RoadAhead>, height: f32) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let small = FontId::proportional(12.0);
    let Some(ahead) = ahead else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Road ahead: waiting for MyWhoosh's road",
            small,
            MUTED,
        );
        return;
    };
    let known = ahead.route.is_some();
    // Unknown roads: the current grade, carried on faintly.
    let grades: Vec<f64> = if known {
        ahead.grades.iter().map(|&g| f64::from(g)).collect()
    } else {
        let count = (ahead.length_m / STEP_M).ceil() as usize;
        vec![ahead.grades.first().map_or(0.0, |&g| f64::from(g)); count.max(1)]
    };
    let heights: Vec<f64> = std::iter::once(0.0)
        .chain(grades.iter().scan(0.0, |h, g| {
            *h += g / 100.0 * STEP_M;
            Some(*h)
        }))
        .collect();
    let mut camera = Camera {
        rect,
        near_m: DEPTH * ahead.length_m.max(STEP_M),
        horizon: rect.top() + TEXT_ROOM + 2.0,
        ground: rect.bottom() - 2.0,
        half_width: rect.width() * 0.34,
        height_scale: 1.0,
    };
    // Exaggerate heights until the highest point or a modest rise reaches the top.
    let top = rect.top() + TEXT_ROOM;
    let far = camera.point(ahead.length_m, 0.0, 0.0).y;
    let floor_rise = MIN_RELIEF * ahead.length_m;
    let mut scale = f64::from(far - top) / (floor_rise * f64::from(camera.shrink(ahead.length_m)));
    for (k, &h) in heights.iter().enumerate().filter(|(_, h)| **h > 0.0) {
        let z = k as f64 * STEP_M;
        let room = f64::from(camera.point(z, 0.0, 0.0).y - top);
        scale = scale.min(room / (h * f64::from(camera.shrink(z))));
    }
    camera.height_scale = scale.max(0.0) as f32;
    // The road's sides reach down to the rider's level, or to the lowest point below it.
    let base = heights.iter().copied().fold(0.0, f64::min);

    // Distant road fades into the background; an unknown road is only hinted at.
    let fade = |c: Color32, z: f64| {
        let c = c.lerp_to_gamma(BACKGROUND, 0.45 * (1.0 - camera.shrink(z)));
        if known { c } else { c.gamma_multiply(0.35) }
    };
    let grid = grid_m(ahead.length_m);
    // A flat grid at the rider's level: the road above it climbs, below it descends.
    let ground = Stroke::new(1.0_f32, Color32::from_white_alpha(18));
    let mut z = 0.0;
    while z <= ahead.length_m + 1e-6 {
        painter.line_segment(
            [camera.point(z, -GROUND, 0.0), camera.point(z, GROUND, 0.0)],
            ground,
        );
        z += grid;
    }
    for lane in [-GROUND, -1.45, 1.45, GROUND] {
        painter.line_segment(
            [
                camera.point(0.0, lane, 0.0),
                camera.point(ahead.length_m, lane, 0.0),
            ],
            ground,
        );
    }
    let mut labels = Vec::new();
    // Far to near, so nearer rises hide what lies behind them.
    for k in (0..grades.len()).rev() {
        let (z0, z1) = (k as f64 * STEP_M, (k + 1) as f64 * STEP_M);
        let (h0, h1) = (heights[k], heights[k + 1]);
        let color = grade_color(grades[k]);
        let mut mesh = Mesh::default();
        for lane in [-1.0, 1.0] {
            let side = fade(color.lerp_to_gamma(BACKGROUND, 0.8), z1);
            quad(
                &mut mesh,
                [
                    (camera.point(z0, lane, h0), side),
                    (camera.point(z1, lane, h1), side),
                    (camera.point(z1, lane, base), side),
                    (camera.point(z0, lane, base), side),
                ],
            );
        }
        // Rising pieces face the eye and look lighter.
        let light = (1.0 + (grades[k] / 40.0)).clamp(0.75, 1.15) as f32;
        let top_color = |z| fade(color.gamma_multiply(light.min(1.0)), z);
        quad(
            &mut mesh,
            [
                (camera.point(z0, -1.0, h0), top_color(z0)),
                (camera.point(z0, 1.0, h0), top_color(z0)),
                (camera.point(z1, 1.0, h1), top_color(z1)),
                (camera.point(z1, -1.0, h1), top_color(z1)),
            ],
        );
        painter.add(egui::Shape::mesh(mesh));
        let line = Stroke::new(
            1.0_f32,
            Color32::from_white_alpha(if known { 70 } else { 30 }),
        );
        for lane in LANES {
            painter.line_segment(
                [camera.point(z0, lane, h0), camera.point(z1, lane, h1)],
                line,
            );
        }
        if k > 0 && (z0 / grid - (z0 / grid).round()).abs() < 1e-6 {
            let cross = Stroke::new(
                1.0_f32,
                Color32::from_white_alpha(if known { 110 } else { 40 }),
            );
            painter.line_segment(
                [camera.point(z0, -1.0, h0), camera.point(z0, 1.0, h0)],
                cross,
            );
            if known && (z0 / (2.0 * grid) - (z0 / (2.0 * grid)).round()).abs() < 1e-6 {
                labels.push((camera.point(z0, 1.0, h0), format!("{z0:.0} m")));
            }
        }
    }
    let tiny = FontId::proportional(10.0);
    for (at, text) in labels {
        painter.text(
            at + egui::vec2(4.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            tiny.clone(),
            MUTED,
        );
    }

    let text_at = pos2(rect.left() + 2.0, rect.top() + 1.0);
    if known {
        let rise = heights.last().copied().unwrap_or(0.0);
        let length = grades.len() as f64 * STEP_M;
        let steepest = grades.iter().copied().fold(f64::MIN, f64::max);
        let summary = format!(
            "{length:.0} m ahead: {rise:+.0} m, avg {:+.1} %, max {steepest:+.1} %",
            rise / length * 100.0
        );
        painter.text(
            text_at,
            Align2::LEFT_TOP,
            summary,
            small.clone(),
            Color32::from_gray(220),
        );
        // Beside the summary only where there is room (the Ride tab, not the overlay).
        if let Some(route) = ahead.route.as_ref().filter(|_| rect.width() > 420.0) {
            painter.text(
                pos2(rect.right() - 2.0, rect.top() + 1.0),
                Align2::RIGHT_TOP,
                route,
                FontId::proportional(10.0),
                MUTED,
            );
        }
    } else {
        let text = format!(
            "Road not known yet, recording it ({:.1} km)",
            ahead.ridden_m / 1000.0
        );
        painter.text(text_at, Align2::LEFT_TOP, text, small, MUTED);
    }
}

fn quad(mesh: &mut Mesh, corners: [(Pos2, Color32); 4]) {
    let first = u32::try_from(mesh.vertices.len()).unwrap_or(u32::MAX);
    for (pos, color) in corners {
        mesh.colored_vertex(pos, color);
    }
    mesh.add_triangle(first, first + 1, first + 2);
    mesh.add_triangle(first, first + 2, first + 3);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_go_from_blue_down_to_red_up() {
        let [r_down, _, b_down, _] = grade_color(-8.0).to_array();
        assert!(b_down > r_down);
        assert_eq!(grade_color(0.0), Color32::from_rgb(46, 196, 143));
        let [r_up, g_up, _, _] = grade_color(10.0).to_array();
        assert!(r_up > g_up);
        assert_eq!(grade_color(30.0), grade_color(14.0));
    }

    #[test]
    fn the_camera_shrinks_and_raises_with_distance() {
        let camera = Camera {
            rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 140.0)),
            near_m: 70.0,
            horizon: 20.0,
            ground: 136.0,
            half_width: 120.0,
            height_scale: 8.0,
        };
        let (near, far) = (camera.point(0.0, 1.0, 0.0), camera.point(200.0, 1.0, 0.0));
        assert!(far.y < near.y && far.x < near.x && far.x > 150.0);
        assert!(camera.point(100.0, 0.0, 5.0).y < camera.point(100.0, 0.0, 0.0).y);
        assert_eq!(grid_m(100.0), 10.0);
        assert_eq!(grid_m(200.0), 25.0);
        assert_eq!(grid_m(500.0), 50.0);
    }
}

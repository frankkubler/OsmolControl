//! Compact always-on-top window for riding: gear, power, cadence, grade, heart rate and the
//! road ahead. Drag it anywhere.
use crate::backend::Backend;
use crate::{ACCENT, MUTED};
use bike_session::{Mode, Settings, Status};
use eframe::egui::{self, RichText};

const TITLE: &str = "OsmolControl overlay";
/// Height of the road ahead in the overlay.
const ROAD_HEIGHT: f32 = 140.0;

/// Metres of road ahead the overlay draws with `settings`: none in Controller only mode, where
/// OsmolControl never sees MyWhoosh's road.
pub fn road_ahead_m(settings: &Settings) -> u16 {
    if settings.mode == Mode::ControllerOnly {
        0
    } else {
        settings.road_ahead_m
    }
}

/// Whether the overlay's background can let the game show through: on X11 with a 32-bit visual
/// (a compositing desktop then blends it). Elsewhere it stays solid.
pub fn transparency() -> bool {
    #[cfg(target_os = "linux")]
    return crate::x11::active() && crate::x11::argb_visual();
    #[cfg(not(target_os = "linux"))]
    false
}

/// Opacity of the overlay's background with `settings`, in percent: solid where the window
/// cannot be transparent.
pub fn background_percent(settings: &Settings) -> u8 {
    if transparency() {
        settings.overlay_background_percent.min(100)
    } else {
        100
    }
}

/// The overlay's background at `percent` opacity.
fn background(percent: u8) -> egui::Color32 {
    let alpha = (f32::from(percent.min(100)) * 2.55).round() as u8;
    egui::Color32::from_rgba_unmultiplied(0x14, 0x16, 0x1a, alpha)
}

/// Window size, taller with the road ahead (`road_ahead_m` > 0).
pub fn size(road_ahead_m: u16) -> [f32; 2] {
    if road_ahead_m > 0 {
        [300.0, 150.0 + ROAD_HEIGHT + 6.0]
    } else {
        [300.0, 150.0]
    }
}

/// Returns false when the user closed the overlay. `background_percent`: see
/// [`background_percent`].
pub fn show(
    ctx: &egui::Context,
    status: &Status,
    backend: &Backend,
    road_ahead_m: u16,
    background_percent: u8,
) -> bool {
    let mut open = true;
    // On X11 the window starts hidden and is shown once it is an on-screen display (window
    // types only count when a window is mapped). (last pass drawn, shown)
    let id = egui::Id::new("overlay-window");
    let pass = ctx.cumulative_pass_nr();
    let (last, shown) = ctx
        .data(|d| d.get_temp::<(u64, bool)>(id))
        .unwrap_or_default();
    // Not drawn on the previous pass: the overlay was closed, this is a new window.
    let mut shown = (shown && last + 1 >= pass) || !lift();
    let mut builder = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size(size(road_ahead_m))
        .with_always_on_top()
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(transparency())
        .with_visible(shown);
    if let Some(icon) = crate::icon() {
        builder = builder.with_icon(icon);
    }
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("overlay"),
        builder,
        |ctx, _class| {
            if ctx.input(|i| i.viewport().close_requested()) {
                open = false;
            }
            if !shown {
                #[cfg(target_os = "linux")]
                if let Err(e) = crate::x11::on_screen_display(TITLE) {
                    tracing::warn!("overlay may hide behind fullscreen games: {e:#}");
                }
                shown = true;
            }
            panel(
                ctx,
                status,
                backend,
                &mut open,
                road_ahead_m,
                background_percent,
            );
        },
    );
    ctx.data_mut(|d| d.insert_temp(id, (pass, shown)));
    open
}

/// Window managers do not move on-screen displays, so the overlay follows the pointer itself:
/// the window keeps its offset to the pointer from the moment it was grabbed. Screen positions
/// come from X11, as window-relative ones shift while the window moves.
#[cfg(target_os = "linux")]
fn drag_by_hand(ctx: &egui::Context, drag: &egui::Response) {
    let id = egui::Id::new("overlay-grab");
    let screen = || {
        let (x, y) = crate::x11::pointer()?;
        Some(egui::pos2(f32::from(x), f32::from(y)) / ctx.pixels_per_point())
    };
    // Grabbed where the button went down; the window has not moved yet at that point.
    if drag.drag_started()
        && let (Some(press), Some(inner), Some(outer)) = ctx.input(|i| {
            let v = i.viewport();
            (i.pointer.press_origin(), v.inner_rect, v.outer_rect)
        })
    {
        ctx.data_mut(|d| d.insert_temp(id, press.to_vec2() + (inner.min - outer.min)));
    }
    if !drag.dragged() {
        ctx.data_mut(|d| d.remove::<egui::Vec2>(id));
        return;
    }
    if let (Some(grab), Some(pointer)) = (ctx.data(|d| d.get_temp::<egui::Vec2>(id)), screen()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pointer - grab));
        // Keep following while the button is held, even between pointer events.
        ctx.request_repaint();
    }
}

/// Whether the overlay is raised above fullscreen games by hand (X11 on Linux).
fn lift() -> bool {
    #[cfg(target_os = "linux")]
    return crate::x11::active();
    #[cfg(not(target_os = "linux"))]
    false
}

/// The overlay's contents, drawn into whichever viewport `ctx` belongs to, on a background of
/// `background_percent` opacity.
pub fn panel(
    ctx: &egui::Context,
    status: &Status,
    backend: &Backend,
    open: &mut bool,
    road_ahead_m: u16,
    background_percent: u8,
) {
    egui::CentralPanel::default()
        .frame(
            egui::Frame::default()
                .fill(background(background_percent))
                .inner_margin(10),
        )
        .show(ctx, |ui| {
            // Selectable text would take the drag; grabbing any text moves the overlay instead.
            ui.style_mut().interaction.selectable_labels = false;
            let drag = ui.interact(
                ui.max_rect(),
                egui::Id::new("overlay-drag"),
                egui::Sense::click_and_drag(),
            );
            if lift() {
                #[cfg(target_os = "linux")]
                drag_by_hand(ctx, &drag);
            } else if drag.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            ui.horizontal(|ui| {
                match (status.mode, status.gear) {
                    (Mode::OsmolGears, Some(g)) => {
                        ui.label(
                            RichText::new(g.number.to_string())
                                .size(46.0)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.vertical(|ui| {
                            ui.label(RichText::new(format!("/ {}", g.of)).color(MUTED));
                            ui.label(
                                RichText::new(format!("{}×{}", g.chainring, g.cog))
                                    .size(18.0)
                                    .strong(),
                            );
                        });
                    }
                    _ => {
                        ui.label(RichText::new("OsmolControl").size(18.0).strong());
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    if ui
                        .small_button("🗙")
                        .on_hover_text("Close overlay")
                        .clicked()
                    {
                        *open = false;
                    }
                    if ui.small_button("+").on_hover_text("Harder").clicked() {
                        backend.shift(true);
                    }
                    if ui.small_button("−").on_hover_text("Easier").clicked() {
                        backend.shift(false);
                    }
                    if status.heart_rate.name.is_some() {
                        let bpm = status
                            .heart_rate_bpm
                            .filter(|_| status.heart_rate_fresh())
                            .map_or_else(|| "–".into(), |b| b.to_string());
                        ui.add_space(6.0);
                        ui.label(RichText::new(format!("♥ {bpm}")).size(18.0).strong());
                    }
                });
            });
            let fresh = status.telemetry_fresh();
            let text = |v: Option<String>| v.unwrap_or_else(|| "–".into());
            ui.horizontal(|ui| {
                let power = text(status.power_w.filter(|_| fresh).map(|w| w.to_string()));
                let cadence = text(
                    status
                        .cadence_rpm
                        .filter(|_| fresh)
                        .map(|c| format!("{c:.0}")),
                );
                let grade = text(status.grade_percent.map(|g| format!("{g:+.1}")));
                ui.label(RichText::new(format!("{power} W")).size(22.0).strong());
                ui.label(RichText::new(format!("{cadence} rpm")).size(22.0).strong());
                ui.label(RichText::new(format!("{grade} %")).size(22.0).color(MUTED));
            });
            if road_ahead_m > 0 {
                ui.add_space(4.0);
                crate::road::view(ui, status.road_ahead.as_ref(), ROAD_HEIGHT);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses at `at`, moves the pointer away while held and returns what egui drags.
    fn drag_from(at: egui::Pos2) -> Option<egui::Id> {
        let ctx = egui::Context::default();
        let Ok(backend) = Backend::new(ctx.clone()) else {
            panic!("no backend");
        };
        let status = Status::default();
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    size(200).into(),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                panel(ctx, &status, &backend, &mut true, 200, 100);
            });
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(at)]);
        frame(vec![button(at, true)]);
        let mut dragged = None;
        for step in 1..=5 {
            frame(vec![egui::Event::PointerMoved(
                at + egui::vec2(10.0, 4.0) * step as f32,
            )]);
            dragged = dragged.or(ctx.dragged_id());
        }
        frame(vec![button(at + egui::vec2(50.0, 20.0), false)]);
        dragged
    }

    #[test]
    fn controller_only_rides_keep_the_overlay_compact() {
        let mut settings = Settings::default();
        assert_eq!(road_ahead_m(&settings), 200);
        settings.road_ahead_m = 500;
        assert_eq!(road_ahead_m(&settings), 500);
        settings.mode = Mode::ControllerOnly;
        assert_eq!(road_ahead_m(&settings), 0);
        assert_eq!(size(road_ahead_m(&settings)), [300.0, 150.0]);
    }

    #[test]
    fn the_background_follows_its_opacity() {
        assert_eq!(background(100), egui::Color32::from_rgb(0x14, 0x16, 0x1a));
        assert_eq!(background(0).a(), 0);
        assert_eq!(background(50).a(), 128);
        assert_eq!(background(250), background(100), "beyond 100 % stays solid");
        let mut settings = Settings::default();
        assert_eq!(background_percent(&settings), 100);
        settings.overlay_background_percent = 40;
        let expected = if transparency() { 40 } else { 100 };
        assert_eq!(background_percent(&settings), expected);
    }

    #[test]
    fn grabbing_any_text_moves_the_overlay() {
        let overlay = Some(egui::Id::new("overlay-drag"));
        // The title, the power reading, an empty spot and the road ahead.
        for at in [(40.0, 20.0), (30.0, 55.0), (150.0, 120.0), (150.0, 230.0)] {
            assert_eq!(drag_from(at.into()), overlay, "grabbed at {at:?}");
        }
    }
}

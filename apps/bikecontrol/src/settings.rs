//! Settings tab: how OsmolControl works with MyWhoosh, rider mass, the road ahead, network and
//! Bluetooth.
use crate::{MUTED, WARN};
use bike_session::routes::{self, RouteFile};
use bike_session::{Mode, ROAD_AHEAD_CHOICES, Settings};
use eframe::egui::{self, RichText};
use std::net::Ipv4Addr;
use std::path::PathBuf;

/// Roads known for the road ahead, read from disk when shown and after changes.
#[derive(Default)]
pub struct Roads {
    list: Option<Vec<RouteFile>>,
    message: Option<String>,
}

impl Roads {
    /// Add the roads of dropped ride files.
    pub fn import(&mut self, files: &[PathBuf], running: bool) {
        let mut lines = Vec::new();
        for file in files {
            let name = file.file_name().map_or_else(
                || file.display().to_string(),
                |n| n.to_string_lossy().into(),
            );
            match routes::import(file) {
                Ok((_, road)) => lines.push(format!(
                    "Added {}: {:.1} km, {:.0} m of climbing.",
                    road.name,
                    road.length_m() / 1000.0,
                    road.climb_m()
                )),
                Err(e) => lines.push(format!("{name}: {e:#}")),
            }
        }
        if running {
            lines.push("New roads are recognized from the next ride.".into());
        }
        self.message = Some(lines.join("\n"));
        self.list = None;
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Known roads").strong());
        ui.label(
            RichText::new(
                "MyWhoosh only sends the grade under your wheel. The road ahead comes from roads \
                 ridden before: the new roads of a ride are added when it ends, and the second \
                 lap of a loop is known during the ride. Drop .fit or .gpx ride files on this window \
                 to add roads you have ridden in MyWhoosh (export them from MyWhoosh, Strava or \
                 Garmin Connect). It takes 1 to 3 km on a known road to find your place.",
            )
            .color(MUTED),
        );
        if let Some(message) = &self.message {
            ui.label(message);
        }
        let list = self.list.get_or_insert_with(routes::list);
        let mut removed = false;
        if list.is_empty() {
            ui.label(RichText::new("None yet.").color(MUTED));
        }
        // The list comes sorted by folder, the routes folder itself first.
        let mut groups: Vec<(&str, Vec<&RouteFile>)> = Vec::new();
        for road in list.iter() {
            match groups.last_mut() {
                Some((folder, roads)) if *folder == road.folder => roads.push(road),
                _ => groups.push((&road.folder, vec![road])),
            }
        }
        for (folder, roads) in &groups {
            if folder.is_empty() {
                removed |= road_grid(ui, folder, roads, &mut self.message);
            } else {
                egui::CollapsingHeader::new(format!("{folder} ({})", roads.len()))
                    .id_salt(("road folder", folder))
                    .show(ui, |ui| {
                        removed |= road_grid(ui, folder, roads, &mut self.message);
                    });
            }
        }
        if removed {
            self.list = None;
        }
        if let Some(dir) = routes::routes_dir() {
            ui.label(
                RichText::new(format!(
                    "Stored in {}; its subfolders (one per MyWhoosh world, say) are read too.",
                    dir.display()
                ))
                .color(MUTED),
            );
        }
    }
}

/// The roads of one folder, with a Delete button each; true when one was deleted.
fn road_grid(
    ui: &mut egui::Ui,
    folder: &str,
    roads: &[&RouteFile],
    message: &mut Option<String>,
) -> bool {
    let mut removed = false;
    egui::Grid::new(("roads", folder))
        .num_columns(4)
        .spacing([12.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            for road in roads {
                ui.label(&road.name);
                ui.label(format!("{:.1} km", road.length_m / 1000.0));
                ui.label(format!("{:.0} m up", road.climb_m));
                if ui.small_button("Delete").clicked() {
                    *message = Some(match routes::remove(&road.path) {
                        Ok(()) => format!("Deleted {}.", road.name),
                        Err(e) => format!("{e:#}"),
                    });
                    removed = true;
                }
                ui.end_row();
            }
        });
    removed
}

/// Climb difficulty presets, in percent of the real road grade.
const DIFFICULTY_PRESETS: [(f64, &str); 6] = [
    (25.0, "Recovery"),
    (50.0, "Easy"),
    (75.0, "Moderate"),
    (100.0, "Real road"),
    (125.0, "Hard"),
    (150.0, "Brutal"),
];

/// Name of the nearest preset at or below `percent`.
fn difficulty_label(percent: f64) -> &'static str {
    DIFFICULTY_PRESETS
        .iter()
        .rev()
        .find(|(p, _)| percent >= p - 0.5)
        .map_or(DIFFICULTY_PRESETS[0].1, |(_, label)| label)
}

/// `demo_address` replaces the detected LAN address in demo mode (screenshots).
pub fn show(
    ui: &mut egui::Ui,
    settings: &mut Settings,
    running: bool,
    demo_address: Option<Ipv4Addr>,
    roads: &mut Roads,
) {
    if running {
        ui.label(RichText::new("Changes apply from the next ride.").color(WARN));
    }
    ui.label(RichText::new("Mode").strong());
    for mode in Mode::ALL {
        ui.radio_value(
            &mut settings.mode,
            mode,
            RichText::new(mode.label()).size(15.0),
        );
        ui.indent(mode.label(), |ui| {
            ui.label(RichText::new(mode.description()).color(MUTED));
        });
    }
    ui.separator();

    egui::Grid::new("settings")
        .num_columns(2)
        .spacing([16.0, 10.0])
        .show(ui, |ui| {
            ui.label("Rider + bike");
            ui.add(
                egui::DragValue::new(&mut settings.mass_kg)
                    .range(30.0..=200.0)
                    .speed(0.5)
                    .suffix(" kg"),
            );
            ui.end_row();

            ui.label("Climb difficulty").on_hover_text(
                "How hard MyWhoosh's hills feel with virtual shifting. 100 % rides the road grade \
                 shown in MyWhoosh; MyWhoosh's own halving of the grade is undone.",
            );
            // The label sits beside the slider; the presets get their own row below it, as a
            // grid centres a label against everything in its row.
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = 240.0;
                ui.add(
                    egui::Slider::new(&mut settings.difficulty_percent, 25.0..=150.0)
                        .smart_aim(false)
                        .fixed_decimals(0)
                        .suffix(" %"),
                );
                ui.label(RichText::new(difficulty_label(settings.difficulty_percent)).color(MUTED));
            });
            ui.end_row();

            ui.label("");
            ui.vertical(|ui| {
                for row in DIFFICULTY_PRESETS.chunks(3) {
                    ui.horizontal(|ui| {
                        for &(percent, label) in row {
                            let current = (settings.difficulty_percent - percent).abs() < 0.5;
                            if ui
                                .selectable_label(current, format!("{label} {percent:.0} %"))
                                .clicked()
                            {
                                settings.difficulty_percent = percent;
                            }
                        }
                    });
                }
            });
            ui.end_row();

            ui.label("Road ahead").on_hover_text(
                "Draw the next metres of MyWhoosh's road in the overlay and the Ride tab, \
                 coloured by grade. Needs OsmolControl as the trainer (not Controller only).",
            );
            ui.horizontal(|ui| {
                for metres in ROAD_AHEAD_CHOICES {
                    let label = if metres == 0 {
                        "Off".to_string()
                    } else {
                        format!("{metres} m")
                    };
                    ui.selectable_value(&mut settings.road_ahead_m, metres, label);
                }
            });
            ui.end_row();

            ui.label("Overlay background").on_hover_text(
                "How solid the overlay's background is: lower lets MyWhoosh show through. The \
                 numbers, buttons and road ahead stay solid. Applies at once, even during a ride.",
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = 240.0;
                let available = crate::overlay::transparency();
                ui.add_enabled(
                    available,
                    egui::Slider::new(&mut settings.overlay_background_percent, 0..=100)
                        .step_by(5.0)
                        .suffix(" %"),
                );
                if !available {
                    ui.label(RichText::new("Solid on this desktop").color(MUTED))
                        .on_hover_text(
                            "A see-through overlay needs Linux with X11 (XWayland counts) and a \
                             desktop that blends windows, such as KDE Plasma or GNOME.",
                        );
                }
            });
            ui.end_row();

            ui.label("Heart rate");
            ui.checkbox(&mut settings.heart_rate, "Use a heart rate strap")
                .on_hover_text(
                    "Look for a Bluetooth heart rate strap when a ride starts and pass its \
                     readings to MyWhoosh. Off: no search, the ride starts a few seconds sooner.",
                );
            ui.end_row();

            ui.label("Network address");
            ui.horizontal(|ui| {
                let mut auto = settings.bind.is_none();
                if ui.checkbox(&mut auto, "Automatic").changed() {
                    settings.bind = if auto {
                        None
                    } else {
                        bike_session::lan_address().ok()
                    };
                }
                if let Some(address) = &mut settings.bind {
                    let mut text = address.to_string();
                    if ui
                        .add(egui::TextEdit::singleline(&mut text).desired_width(130.0))
                        .changed()
                        && let Ok(parsed) = text.parse::<Ipv4Addr>()
                    {
                        *address = parsed;
                    }
                } else if let Some(found) =
                    demo_address.or_else(|| bike_session::lan_address().ok())
                {
                    ui.label(RichText::new(found.to_string()).color(MUTED));
                }
            });
            ui.end_row();

            ui.label("Bluetooth adapter");
            ui.add(egui::DragValue::new(&mut settings.adapter).range(0..=7));
            ui.end_row();
        });
    ui.label(
        RichText::new(
            "Adapter 0 is the system default; change it only with several Bluetooth adapters.",
        )
        .color(MUTED),
    );
    ui.separator();
    roads.show(ui);
    ui.separator();
    if ui.button("Reset to defaults").clicked() {
        *settings = Settings::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difficulty_names_the_preset_at_or_below() {
        assert_eq!(difficulty_label(100.0), "Real road");
        assert_eq!(
            difficulty_label(99.6),
            "Real road",
            "rounding to the preset"
        );
        assert_eq!(difficulty_label(99.0), "Moderate");
        assert_eq!(difficulty_label(150.0), "Brutal");
        assert_eq!(
            difficulty_label(10.0),
            "Recovery",
            "below the lowest preset"
        );
        for (percent, label) in DIFFICULTY_PRESETS {
            assert_eq!(difficulty_label(percent), label);
        }
    }
}

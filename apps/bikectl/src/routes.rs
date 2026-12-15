//! `bikectl routes`: the roads known for the road ahead.
use anyhow::{Result, bail};
use bike_session::routes;
use std::path::PathBuf;

/// List stored routes, or import ride files.
pub fn run(import: &[PathBuf], remove: Option<&str>) -> Result<()> {
    if let Some(name) = remove {
        let found: Vec<_> = routes::list()
            .into_iter()
            .filter(|r| r.name.eq_ignore_ascii_case(name))
            .collect();
        match found.as_slice() {
            [] => bail!("no stored route called {name:?}; `bikectl routes` lists them"),
            [one] => {
                routes::remove(&one.path)?;
                out!("Removed {}", one.name);
            }
            _ => bail!(
                "several routes are called {name:?}; delete the file you want in {}",
                folder()
            ),
        }
        return Ok(());
    }
    if !import.is_empty() {
        for file in import {
            match routes::import(file) {
                Ok((_, road)) => out!(
                    "Imported {}: {:.1} km, {:.0} m of climbing",
                    road.name,
                    road.length_m() / 1000.0,
                    road.climb_m()
                ),
                Err(e) => out!("{}: {e:#}", file.display()),
            }
        }
        return Ok(());
    }
    let stored = routes::list();
    if stored.is_empty() {
        out!(
            "No stored routes yet. Rides on new roads are added when they end; import ride files with `bikectl routes --import <file.fit|file.gpx>`."
        );
    }
    let mut shown = None;
    for r in &stored {
        if shown != Some(&r.folder) {
            shown = Some(&r.folder);
            if !r.folder.is_empty() {
                out!("{}/", r.folder);
            }
        }
        let indent = if r.folder.is_empty() { "" } else { "  " };
        out!(
            "{indent}{:<width$} {:>6.1} km {:>6.0} m climbing",
            r.name,
            r.length_m / 1000.0,
            r.climb_m,
            width = 48 - indent.len()
        );
    }
    out!("Folder: {}", folder());
    Ok(())
}

fn folder() -> String {
    routes::routes_dir().map_or_else(|| "(no config folder)".into(), |d| d.display().to_string())
}

//! Stored roads for the road ahead: one JSON file per route in the `routes` folder next to
//! `controllers.json`, or in its subfolders (one per MyWhoosh world, say). The roads of a ride
//! that were not stored yet are added when it ends; FIT and GPX ride files can be imported.
//! Both go to the `routes` folder itself.
use anyhow::{Context, Result, anyhow, bail};
use bike_terrain::Profile;
use std::path::{Component, Path, PathBuf};

/// Subfolders of the routes folder are searched this deep.
const MAX_DEPTH: usize = 4;

/// `routes` in the app's config folder.
pub fn routes_dir() -> Option<PathBuf> {
    Some(crate::config_dir()?.join("routes"))
}

fn dir() -> Result<PathBuf> {
    routes_dir().ok_or_else(|| anyhow!("no config folder for routes"))
}

/// A stored route, for lists.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteFile {
    pub path: PathBuf,
    /// The subfolder holding it, e.g. `France`; empty in the routes folder itself.
    pub folder: String,
    pub name: String,
    pub length_m: f64,
    pub climb_m: f64,
}

/// Every stored route; unreadable files are skipped with a warning.
pub fn load() -> Vec<Profile> {
    dir().map(|d| load_in(&d)).unwrap_or_default()
}

/// Stored routes by folder (the routes folder itself first), then by name, with their files.
pub fn list() -> Vec<RouteFile> {
    dir().map(|d| list_in(&d)).unwrap_or_default()
}

/// Store `profile` under a file name made from its route name; returns the file.
pub fn save(profile: &Profile) -> Result<PathBuf> {
    save_in(&dir()?, profile)
}

/// Read a `.fit` or `.gpx` ride file and store its road, named after the file.
pub fn import(file: &Path) -> Result<(PathBuf, Profile)> {
    let profile = read_ride_file(file)?;
    Ok((save(&profile)?, profile))
}

/// Delete a stored route; only files in the routes folder or its subfolders.
pub fn remove(file: &Path) -> Result<()> {
    remove_in(&dir()?, file)
}

pub fn read_ride_file(file: &Path) -> Result<Profile> {
    let name = file
        .file_stem()
        .map(|s| s.to_string_lossy().replace(['_', '-'], " "))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Imported road".into());
    let extension = file
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    let profile = match extension.as_deref() {
        Some("fit") => {
            let bytes = std::fs::read(file).with_context(|| format!("read {}", file.display()))?;
            bike_terrain::from_fit(name.trim(), &bytes)?
        }
        Some("gpx") => {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("read {}", file.display()))?;
            bike_terrain::from_gpx(name.trim(), &text)?
        }
        _ => bail!("{} is not a .fit or .gpx file", file.display()),
    };
    if profile.length_m() < bike_terrain::STEP_M * 20.0 {
        bail!("{} holds less than 100 m of road", file.display());
    }
    Ok(profile)
}

/// The `.json` files of `dir` and its subfolders. Hidden folders and links to folders are left
/// out.
fn route_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_route_files(dir, 0, &mut files);
    files.sort();
    files
}

fn collect_route_files(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if !hidden && depth < MAX_DEPTH {
                collect_route_files(&path, depth + 1, files);
            }
        } else if path.extension().is_some_and(|e| e == "json") {
            files.push(path);
        }
    }
}

fn read(file: &Path) -> Result<Profile> {
    let json = std::fs::read_to_string(file)?;
    Ok(serde_json::from_str(&json)?)
}

fn load_in(dir: &Path) -> Vec<Profile> {
    route_files(dir)
        .iter()
        .filter_map(|f| {
            read(f)
                .map_err(|e| tracing::warn!("route {} skipped: {e:#}", f.display()))
                .ok()
        })
        .collect()
}

fn list_in(dir: &Path) -> Vec<RouteFile> {
    let mut routes: Vec<RouteFile> = route_files(dir)
        .into_iter()
        .filter_map(|path| {
            let p = read(&path).ok()?;
            let folder = path
                .parent()
                .and_then(|parent| parent.strip_prefix(dir).ok())
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            Some(RouteFile {
                name: p.name.clone(),
                folder,
                length_m: p.length_m(),
                climb_m: p.climb_m(),
                path,
            })
        })
        .collect();
    routes.sort_by_key(|r| (r.folder.to_lowercase(), r.name.to_lowercase()));
    routes
}

fn save_in(dir: &Path, profile: &Profile) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let slug: String = profile
        .name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() {
        "route".into()
    } else {
        slug
    };
    let path = (1..)
        .map(|n| match n {
            1 => dir.join(format!("{slug}.json")),
            n => dir.join(format!("{slug}-{n}.json")),
        })
        .find(|p| !p.exists())
        .ok_or_else(|| anyhow!("no free file name for {slug}"))?;
    let json = serde_json::to_string(profile)?;
    std::fs::write(&path, json + "\n").with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

fn remove_in(dir: &Path, file: &Path) -> Result<()> {
    let inside = file.strip_prefix(dir).is_ok_and(|rest| {
        rest.components().next().is_some()
            && rest.components().all(|c| matches!(c, Component::Normal(_)))
    });
    if !inside || file.extension().is_none_or(|e| e != "json") {
        bail!("{} is not a stored route", file.display());
    }
    std::fs::remove_file(file).with_context(|| format!("delete {}", file.display()))
}

/// "Ride 2026-12-14 17:05 UTC" for a ride ending at `unix_s`.
pub fn ride_name(unix_s: u64) -> String {
    let days = i64::try_from(unix_s / 86_400).unwrap_or(0);
    let (hour, minute) = ((unix_s % 86_400) / 3600, (unix_s % 3600) / 60);
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("Ride {year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_are_saved_listed_loaded_and_removed() {
        let dir = std::env::temp_dir().join(format!("osmol-routes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let road = Profile::from_grades("Col de la Schlucht", vec![5.0; 400]);
        let first = save_in(&dir, &road).unwrap_or_else(|e| panic!("{e:#}"));
        let second = save_in(&dir, &road).unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(first.file_name(), Some("col-de-la-schlucht.json".as_ref()));
        assert_eq!(
            second.file_name(),
            Some("col-de-la-schlucht-2.json".as_ref())
        );
        assert!(std::fs::write(dir.join("broken.json"), "{").is_ok());
        assert_eq!(load_in(&dir), vec![road.clone(), road.clone()]);
        let listed = list_in(&dir);
        assert_eq!(listed.len(), 2);
        assert!((listed[0].length_m - 2000.0).abs() < 1e-9);
        assert!((listed[0].climb_m - 100.0).abs() < 1e-6);
        assert!(remove_in(&dir, &second).is_ok());
        assert!(remove_in(&dir, Path::new("/etc/passwd")).is_err());
        assert_eq!(list_in(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subfolders_are_read_and_listed_by_folder() {
        let dir = std::env::temp_dir().join(format!("osmol-route-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ride = Profile::from_grades("Ride 2026-12-14 17:05 UTC", vec![2.0; 400]);
        let col = Profile::from_grades("Col du Galibier (France)", vec![7.0; 400]);
        let cedar = Profile::from_grades("Cedar Ascent (Lebanon)", vec![6.0; 400]);
        let top = save_in(&dir, &ride).unwrap_or_else(|e| panic!("{e:#}"));
        let france = save_in(&dir.join("France"), &col).unwrap_or_else(|e| panic!("{e:#}"));
        assert!(save_in(&dir.join("Lebanon"), &cedar).is_ok());
        assert!(save_in(&dir.join(".trash"), &cedar).is_ok());
        assert_eq!(load_in(&dir).len(), 3);
        let listed: Vec<_> = list_in(&dir)
            .into_iter()
            .map(|r| (r.folder, r.name))
            .collect();
        assert_eq!(
            listed,
            vec![
                (String::new(), ride.name.clone()),
                ("France".into(), col.name.clone()),
                ("Lebanon".into(), cedar.name.clone()),
            ]
        );
        assert!(remove_in(&dir, &france).is_ok());
        assert!(remove_in(&dir, &dir.join("Lebanon/../../escape.json")).is_err());
        assert_eq!(list_in(&dir).len(), 2);
        assert!(top.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ride_files_are_read_by_extension() {
        let dir = std::env::temp_dir().join(format!("osmol-ride-files-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let gpx = dir.join("Petit_Ballon.gpx");
        let mut text = String::from("<gpx><trk><trkseg>");
        for i in 0..40 {
            let lat = 47.9 + f64::from(i) * 0.001;
            text += &format!(
                "<trkpt lat=\"{lat}\" lon=\"7.1\"><ele>{}</ele></trkpt>",
                i * 7
            );
        }
        text += "</trkseg></trk></gpx>";
        assert!(std::fs::write(&gpx, text).is_ok());
        let profile = read_ride_file(&gpx).unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(profile.name, "Petit Ballon");
        assert!(profile.climb_m() > 250.0);
        assert!(read_ride_file(&dir.join("notes.txt")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ride_names_carry_the_utc_date() {
        assert_eq!(ride_name(0), "Ride 1970-01-01 00:00 UTC");
        // 2026-12-14 17:05:30 UTC.
        assert_eq!(ride_name(1_797_267_930), "Ride 2026-12-14 17:05 UTC");
        assert_eq!(ride_name(951_782_400), "Ride 2000-02-29 00:00 UTC");
    }
}

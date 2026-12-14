//! Routes from ride files: FIT (MyWhoosh, Garmin and Wahoo exports) and GPX (Strava exports).
use crate::Profile;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ImportError {
    #[error("not a readable FIT file: {0}")]
    Fit(String),
    #[error("no track points with both a position or distance and an altitude")]
    NoAltitude,
}

/// Distance and altitude of each `record` message.
pub fn from_fit(name: &str, bytes: &[u8]) -> Result<Profile, ImportError> {
    let records = fitparser::from_bytes(bytes).map_err(|e| ImportError::Fit(e.to_string()))?;
    let mut points = Vec::new();
    for record in records
        .iter()
        .filter(|r| r.kind() == fitparser::profile::MesgNum::Record)
    {
        let (mut distance, mut altitude, mut enhanced) = (None, None, None);
        for field in record.fields() {
            let value = || -> Option<f64> { field.value().clone().try_into().ok() };
            match field.name() {
                "distance" => distance = value(),
                "altitude" => altitude = value(),
                "enhanced_altitude" => enhanced = value(),
                _ => {}
            }
        }
        if let (Some(d), Some(a)) = (distance, enhanced.or(altitude)) {
            points.push((d, a));
        }
    }
    Profile::from_points(name, &points).ok_or(ImportError::NoAltitude)
}

/// Track (or route) points with an elevation; distance is measured between positions.
pub fn from_gpx(name: &str, text: &str) -> Result<Profile, ImportError> {
    let mut points = Vec::new();
    let (mut distance, mut last) = (0.0, None);
    let mut rest = text;
    while let Some(at) = ["<trkpt", "<rtept"]
        .iter()
        .filter_map(|tag| rest.find(tag))
        .min()
    {
        rest = &rest[at + 6..];
        let Some(tag_end) = rest.find('>') else {
            break;
        };
        let (tag, body) = rest.split_at(tag_end);
        let body = if tag.ends_with('/') {
            ""
        } else {
            let close = ["</trkpt>", "</rtept>"]
                .iter()
                .filter_map(|t| body.find(t))
                .min()
                .unwrap_or(body.len());
            &body[..close]
        };
        let (Some(lat), Some(lon)) = (attribute(tag, "lat"), attribute(tag, "lon")) else {
            continue;
        };
        if let Some(previous) = last {
            distance += haversine_m(previous, (lat, lon));
        }
        last = Some((lat, lon));
        if let Some(ele) = element(body, "ele") {
            points.push((distance, ele));
        }
    }
    Profile::from_points(name, &points).ok_or(ImportError::NoAltitude)
}

fn attribute(tag: &str, name: &str) -> Option<f64> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let start = from + i;
        from = start + name.len();
        let before_ok = tag[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
        let after = tag[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value = after[1..].trim_start();
        let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value = &value[1..];
        return value[..value.find(quote)?].trim().parse().ok();
    }
    None
}

fn element(body: &str, name: &str) -> Option<f64> {
    let open = format!("<{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find('<')? + start;
    body[start..end].trim().parse().ok()
}

fn haversine_m((lat1, lon1): (f64, f64), (lat2, lon2): (f64, f64)) -> f64 {
    const EARTH_M: f64 = 6_371_008.8;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let (dp, dl) = ((lat2 - lat1).to_radians(), (lon2 - lon1).to_radians());
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * EARTH_M * a.sqrt().asin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpx_points_give_distance_and_grade() {
        // Due north, 0.001° (about 111 m) apart, climbing 5.56 m each: 5 %.
        let mut gpx = String::from("<?xml version='1.0'?><gpx><trk><trkseg>\n");
        for i in 0..20 {
            let lat = 45.0 + f64::from(i) * 0.001;
            let ele = f64::from(i) * 5.56;
            gpx += &format!(
                "<trkpt lon=\"7.0\" lat=\"{lat}\">\n  <ele>{ele}</ele><time>x</time>\n</trkpt>\n"
            );
        }
        gpx += "<trkpt lat='45.1' lon='7.0'/></trkseg></trk></gpx>";
        let p = from_gpx("Climb", &gpx).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.name, "Climb");
        assert!((p.length_m() - 2110.0).abs() < 10.0, "{}", p.length_m());
        let middle = f64::from(p.grades[p.grades.len() / 2]) / 100.0;
        assert!((middle - 5.0).abs() < 0.1, "{middle}");
    }

    #[test]
    fn fit_records_give_the_road() {
        let fit = include_bytes!("../../../tests/fixtures/climb-descent.fit");
        let p = from_fit("Climb", fit).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(p.grades.len(), 300);
        // FIT stores altitude in 0.2 m steps, so single samples wobble around the grade.
        let mean = |r: std::ops::Range<usize>| {
            let n = r.len() as f64;
            p.grades[r].iter().map(|&g| f64::from(g)).sum::<f64>() / n / 100.0
        };
        assert!(
            (mean(20..180) - 5.0).abs() < 0.05,
            "5 % up: {}",
            mean(20..180)
        );
        assert!(
            (mean(220..280) + 4.0).abs() < 0.05,
            "4 % down: {}",
            mean(220..280)
        );
        assert!(p.grades[20..180].iter().all(|&g| (g - 500).abs() < 100));
        assert!((p.climb_m() - 50.0).abs() < 2.0, "{}", p.climb_m());
    }

    #[test]
    fn files_without_altitude_are_refused() {
        let gpx =
            "<gpx><trkpt lat=\"1\" lon=\"2\"></trkpt><trkpt lat=\"1.1\" lon=\"2\"></trkpt></gpx>";
        assert_eq!(from_gpx("x", gpx), Err(ImportError::NoAltitude));
        assert!(matches!(
            from_fit("x", b"not a fit file"),
            Err(ImportError::Fit(_))
        ));
    }

    #[test]
    fn attributes_need_their_exact_name() {
        assert_eq!(
            attribute(" flat=\"9\" lat = '45.5' lon=\"7\"", "lat"),
            Some(45.5)
        );
        assert_eq!(attribute(" lon=\"7\"", "lat"), None);
    }
}

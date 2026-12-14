//! Tuning check for the road-ahead matcher, on random roads:
//! `cargo run --release -p bike-terrain --example terrain_eval [texture]`.
//!
//! Reports how much unknown road was wrongly placed on a stored route, and on stored routes how
//! soon the rider is placed and how far the road ahead is off, with the app's rider lighter
//! than OsmolControl's model or drafting on gentle grades. `texture` (default 0.4) adds
//! small-scale grade noise; 0 gives smooth hills, the hardest case. With `--files` the stored
//! routes are read back from simulated ride files (altitude in 0.2 m steps every 8 m or so).
use bike_terrain::{Profile, Rider, Road, STEP_M, Tracker};

struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn random_road(seed: u64, length_m: f64, texture: f64) -> Profile {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xAB_CDEF);
    let (mut grades, mut noise) = (Vec::new(), 0.0);
    while grades.len() as f64 * STEP_M < length_m {
        let len = (40.0 + random.next() * 120.0) as usize;
        let peak = random.next() * 9.0 - 3.0;
        for k in 0..len {
            let x = k as f64 / len as f64;
            noise = 0.9 * noise + (random.next() - 0.5) * texture;
            grades.push(peak * (std::f64::consts::PI * x).sin() + noise);
        }
    }
    Profile::from_grades(format!("road {seed}"), grades)
}

/// `road` as a ride file would store it: a point every 8 m or so, altitude in 0.2 m steps.
fn as_ride_file(road: &Profile, seed: u64) -> Profile {
    let mut random = Random(seed ^ 0x5EED);
    let (mut points, mut d) = (Vec::new(), 0.0);
    while d < road.length_m() - STEP_M {
        let altitude: f64 = (0..(d / STEP_M) as usize)
            .map(|k| f64::from(road.grades[k]) / 100.0 * STEP_M / 100.0)
            .sum::<f64>()
            + grade(road, d) / 100.0 * (d % STEP_M);
        points.push((d, (altitude * 5.0).round() / 5.0));
        d += 8.0 * (0.9 + 0.2 * random.next());
    }
    Profile::from_points(road.name.clone(), &points).unwrap_or_else(|| road.clone())
}

fn grade(p: &Profile, m: f64) -> f64 {
    let pos = m / STEP_M;
    let i = pos.floor() as usize;
    let a = p.grades.get(i).map_or(0.0, |&g| f64::from(g) / 100.0);
    let b = p.grades.get(i + 1).map_or(a, |&g| f64::from(g) / 100.0);
    a + (b - a) * (pos - i as f64)
}

fn road(grade_percent: f64) -> Road {
    Road {
        grade_percent,
        wind_mps: 0.0,
        crr: 0.004,
        cw: 0.51,
    }
}

/// The app's rider on `route` from `start_m` for up to `seconds`, sending the grade once a
/// second. `draft` speeds the app's rider up on gentle grades.
fn ride(
    tracker: &mut Tracker,
    route: &Profile,
    start_m: f64,
    seconds: usize,
    (mass_kg, draft): (f64, f64),
    mut each: impl FnMut(&Tracker, f64),
) {
    let mut app = Rider::new(mass_kg);
    let mut at = start_m;
    for _ in 0..seconds {
        let g = grade(route, at);
        let factor = if g.abs() < 2.0 { draft } else { 1.0 };
        at += app.ride(230.0, &road(g), 1.0) * factor;
        if at >= route.length_m() - STEP_M {
            break;
        }
        tracker.set_road(road(grade(route, at)));
        tracker.set_power(230.0);
        for _ in 0..4 {
            tracker.tick(0.25);
        }
        each(tracker, at);
    }
}

fn main() {
    let texture: f64 = std::env::args()
        .skip(1)
        .find_map(|a| a.parse().ok())
        .unwrap_or(0.4);
    let from_files = std::env::args().any(|a| a == "--files");
    let roads: Vec<Profile> = (1..=6).map(|s| random_road(s, 12_000.0, texture)).collect();
    // With --files the stored routes come from simulated ride files, the app rides the roads.
    let stored: Vec<Profile> = if from_files {
        roads
            .iter()
            .zip(1..)
            .map(|(r, s)| as_ride_file(r, s))
            .collect()
    } else {
        roads.clone()
    };

    let (mut wrong_m, mut total_m) = (0.0, 0.0);
    for seed in 100..110 {
        let unknown = random_road(seed, 8000.0, texture);
        let mut tracker = Tracker::new(stored.clone(), 84.0);
        let mut last = 0.0;
        ride(&mut tracker, &unknown, 0.0, 900, (80.0, 1.0), |t, at| {
            let placed = t.ahead(200.0).and_then(|a| a.route);
            if placed.is_some_and(|r| r != "earlier lap") {
                wrong_m += at - last;
            }
            total_m += at - last;
            last = at;
        });
    }
    println!("texture {texture}: {wrong_m:.0} m of {total_m:.0} m of unknown road wrongly placed");

    for (mass_kg, draft) in [(84.0, 1.0), (76.0, 1.0), (84.0, 1.15)] {
        let (mut placed, mut placed_m, mut error, mut samples, mut wrong) = (0, 0.0, 0.0, 0, 0);
        for (i, route) in roads.iter().enumerate() {
            let start = 1000.0 + i as f64 * 1500.0;
            let mut tracker = Tracker::new(stored.clone(), 84.0);
            let mut first: Option<f64> = None;
            ride(
                &mut tracker,
                route,
                start,
                1500,
                (mass_kg, draft),
                |t, at| {
                    let Some(ahead) = t.ahead(200.0) else {
                        return;
                    };
                    let Some(name) = &ahead.route else {
                        return;
                    };
                    if *name != route.name && name != "earlier lap" {
                        wrong += 1;
                    }
                    first.get_or_insert(at - start);
                    let n = ahead.grades.len().max(2);
                    let sum: f64 = (1..ahead.grades.len())
                        .map(|k| {
                            let truth = grade(route, at + k as f64 * STEP_M);
                            (f64::from(ahead.grades[k]) - truth).powi(2)
                        })
                        .sum();
                    error += (sum / (n - 1) as f64).sqrt();
                    samples += 1;
                },
            );
            if let Some(m) = first {
                placed += 1;
                placed_m += m;
            }
        }
        println!(
            "app rider {mass_kg} kg, draft x{draft}: placed on {placed}/{} routes after {:.0} m \
             on average, road ahead off by {:.2} % RMS, {wrong} s on a wrong route",
            roads.len(),
            placed_m / f64::from(placed.max(1)),
            error / f64::from(samples.max(1)),
        );
    }
}

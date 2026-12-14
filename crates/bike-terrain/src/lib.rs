//! The road ahead. MyWhoosh sends only the grade under the wheel (FTMS "Set Indoor Bike
//! Simulation", about once a second), so the next metres come from routes known beforehand:
//! recorded on an earlier ride or lap, or imported from a ride file. The rider is placed on a
//! route by matching the grades of the last few hundred metres against it.
//!
//! Pure: the caller supplies time steps, power and grades, and stores the route files.
mod import;

pub use import::{ImportError, from_fit, from_gpx};
use serde::{Deserialize, Serialize};

/// Spacing of profile samples.
pub const STEP_M: f64 = 5.0;
/// Grades beyond this are noise.
const MAX_GRADE: f64 = 30.0;
const G: f64 = 9.80665;

/// History matched against known roads, in samples (2 km): a few hundred metres of one climb
/// look like many other climbs.
const WINDOW: usize = 400;
/// The shortest history used to place the rider (500 m).
const MIN_WINDOW: usize = 100;
/// History compared around a position already held (1 km).
const CHECK_WINDOW: usize = 200;
/// Grade variation (standard deviation, %) needed to place the rider: on a flat road every
/// position looks alike.
const MIN_RELIEF: f64 = 1.0;
/// Rises and dips needed in the history: one smooth climb looks like many others.
const MIN_TURNS: usize = 4;
/// Grade change (%) that counts as a turn from rising to falling or back.
const TURN: f64 = 0.5;
/// Distance scales tried: the app's speed differs from the model's (drafting, its own physics).
const STRETCHES: [f64; 7] = [0.88, 0.92, 0.96, 1.0, 1.04, 1.08, 1.12];
/// Grade scales accepted: the feed is the map grade already, give or take the app's rounding
/// and smoothing. A fit that needs a scale at either end is refused: any hill can be squeezed
/// into another.
const SCALES: (f64, f64) = (0.9, 1.12);
/// RMS error allowed to place the rider: a share of the history's relief (standard deviation),
/// at most a cap (%). 0.2 means the known road explains 96 % of the grade's variation.
const PLACE_RMS: Limit = Limit {
    floor: 0.0,
    share: 0.2,
    cap: 0.5,
};
/// RMS error allowed to keep a position; the floor covers flat stretches.
const KEEP_RMS: Limit = Limit {
    floor: 0.35,
    share: 0.3,
    cap: 0.6,
};
/// A new position is shown only after it has held for this distance: a wrong one rarely
/// survives the checks that long.
const PROBATION_M: f64 = 400.0;
/// A new position must be found again at the expected place this close (samples) before it
/// is shown.
const CONFIRM: f64 = 10.0;
/// Candidates closer than this (samples) are the same place.
const DISTINCT: f64 = 40.0;
/// A different place must match this much worse, unless its road ahead is the same.
const UNIQUE_RATIO: f64 = 1.5;
/// Roads ahead closer than this (RMS, %) are the same road, e.g. two laps of one loop.
const SAME_ROAD: f64 = 0.6;
/// How far a check around a held position looks, in samples (±20 m): the position moves
/// with the rider in between, a wider look would let a wrong one slide along a similar road.
const LOCAL: f64 = 4.0;
/// Without a fresh grade the road is unknown (ERG workout, pause).
const ROAD_MAX_AGE_S: f64 = 5.0;
const SEARCH_EVERY_S: f64 = 3.0;
const CHECK_EVERY_S: f64 = 2.0;
/// Grades compared per tick while looking for the rider. A search over many stored routes is
/// spread over as many ticks as it needs, so a tick stays around 10 ms at most however many
/// routes are stored (the caller may be relaying the trainer's traffic); with 200 routes of
/// 40 km the rider is placed after about 2.5 km instead of 2.
const SEARCH_BUDGET: usize = 250_000;
/// Failed checks in a row before a position is dropped.
const MAX_MISSES: u32 = 3;
/// A part of a ride off the stored routes and earlier laps is stored as a new route only from
/// this length on: more than the longest stretch needed to place the rider on one.
pub const MIN_ROUTE_M: f64 = 3000.0;
/// An earlier lap of this ride must end this many samples before the history starts.
const LAP_GAP: usize = 40;

/// A road's grade every [`STEP_M`] metres.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    /// Hundredths of a percent; sample `i` covers `i·STEP_M` to `(i+1)·STEP_M`.
    pub grades: Vec<i16>,
}

impl Profile {
    pub fn from_grades(name: impl Into<String>, grades: impl IntoIterator<Item = f64>) -> Self {
        Self {
            name: name.into(),
            grades: grades.into_iter().map(centi).collect(),
        }
    }

    /// From `(distance m, altitude m)` points of a ride file, in riding order. `None` with
    /// less than one step of road.
    pub fn from_points(name: impl Into<String>, points: &[(f64, f64)]) -> Option<Self> {
        let mut road: Vec<(f64, f64)> = Vec::with_capacity(points.len());
        for &(d, a) in points {
            if !(d.is_finite() && a.is_finite()) || road.last().is_some_and(|l| d <= l.0) {
                continue;
            }
            road.push((d, a));
        }
        let (start, end) = (road.first()?.0, road.last()?.0);
        let steps = ((end - start) / STEP_M).floor();
        if steps < 1.0 {
            return None;
        }
        // Altitude every STEP_M, linear between the file's points.
        let mut altitude = Vec::new();
        let mut j = 0;
        for k in 0..=steps as usize {
            let d = start + k as f64 * STEP_M;
            while j + 2 < road.len() && road[j + 1].0 < d {
                j += 1;
            }
            let ((d0, a0), (d1, a1)) = (road[j], road[(j + 1).min(road.len() - 1)]);
            let t = if d1 > d0 {
                ((d - d0) / (d1 - d0)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            altitude.push(a0 + (a1 - a0) * t);
        }
        // Ride files store altitude in 0.2 m steps, a few metres apart: average it over ±20 m
        // and take each grade across 25 m. Against a quantized file this halves the error of a
        // plain 5 m difference (about 0.1 % RMS left).
        let last = altitude.len() - 1;
        let smooth: Vec<f64> = (0..=last)
            .map(|k| {
                let (lo, hi) = (k.saturating_sub(4), (k + 4).min(last));
                altitude[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
            })
            .collect();
        Some(Self::from_grades(
            name,
            (0..last).map(|k| {
                let (lo, hi) = (k.saturating_sub(2), (k + 3).min(last));
                (smooth[hi] - smooth[lo]) / ((hi - lo) as f64 * STEP_M) * 100.0
            }),
        ))
    }

    pub fn length_m(&self) -> f64 {
        self.grades.len() as f64 * STEP_M
    }

    /// Total climbing, in metres.
    pub fn climb_m(&self) -> f64 {
        self.grades
            .iter()
            .map(|&g| (f64::from(g) / 100.0).max(0.0) * STEP_M / 100.0)
            .sum()
    }
}

fn centi(grade: f64) -> i16 {
    // Clamped to ±3000, well inside i16.
    (grade.clamp(-MAX_GRADE, MAX_GRADE) * 100.0).round() as i16
}

/// Grade in percent at sample position `pos`, linear between samples; `None` outside.
fn grade_at(grades: &[i16], pos: f64) -> Option<f64> {
    if pos.is_nan() || pos < 0.0 {
        return None;
    }
    let i = pos.floor() as usize;
    let a = f64::from(*grades.get(i)?);
    let b = grades.get(i + 1).map_or(a, |&g| f64::from(g));
    Some((a + (b - a) * (pos - i as f64)) / 100.0)
}

/// The app's road simulation (FTMS 0x11) in SI units, with the grade as on the app's map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Road {
    pub grade_percent: f64,
    pub wind_mps: f64,
    pub crr: f64,
    /// Wind resistance coefficient, kg/m (CdA·ρ).
    pub cw: f64,
}

/// Speed on the virtual road from the rider's power: the distance clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rider {
    pub mass_kg: f64,
    pub speed_mps: f64,
}

impl Rider {
    pub fn new(mass_kg: f64) -> Self {
        Self {
            mass_kg: mass_kg.max(1.0),
            speed_mps: 0.0,
        }
    }

    /// Ride `dt_s` seconds at `power_w` on `road`; returns the metres covered.
    pub fn ride(&mut self, power_w: f64, road: &Road, dt_s: f64) -> f64 {
        const H: f64 = 0.05;
        let theta = (road.grade_percent / 100.0).atan();
        let slope_and_rolling = self.mass_kg * G * (theta.sin() + road.crr * theta.cos());
        // Wheels and cranks add a few percent of inertia.
        let inertia = self.mass_kg * 1.04;
        let (mut left, mut metres) = (dt_s.max(0.0), 0.0);
        while left > 1e-9 {
            let h = left.min(H);
            left -= h;
            let v = self.speed_mps;
            let air = v + road.wind_mps;
            let resistance = slope_and_rolling + 0.5 * road.cw * air * air.abs();
            let drive = power_w.max(0.0) / v.max(1.0);
            self.speed_mps = (v + (drive - resistance) / inertia * h).clamp(0.0, 30.0);
            metres += self.speed_mps * h;
        }
        metres
    }
}

/// What the overlay draws.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadAhead {
    /// The road the rider was placed on; `None` while this road is unknown.
    pub route: Option<String>,
    /// Grade in percent every [`STEP_M`] from the rider on. Only the current grade while the
    /// road is unknown; shorter than asked near the end of a known road.
    pub grades: Vec<f32>,
    /// The distance asked for.
    pub length_m: f64,
    /// Distance covered on the virtual road this ride.
    pub ridden_m: f64,
}

impl RoadAhead {
    /// Height of each sample's far end above the rider, in metres.
    pub fn heights_m(&self) -> Vec<f64> {
        self.grades
            .iter()
            .scan(0.0, |h, &g| {
                *h += f64::from(g) / 100.0 * STEP_M;
                Some(*h)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Source {
    Route(usize),
    /// An earlier lap of this ride.
    ThisRide,
}

/// Where the rider is on a known road.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fix {
    source: Source,
    /// The rider's position in samples of the source.
    pos: f64,
    /// Source samples per ridden sample.
    stretch: f64,
    /// This ride's grade per source grade.
    scale: f64,
    misses: u32,
    /// Distance ridden since the position was found.
    held_m: f64,
    /// The first ride sample of the history that found it.
    from: usize,
}

#[derive(Debug, Clone, Copy)]
struct Limit {
    floor: f64,
    share: f64,
    cap: f64,
}

#[derive(Debug, Clone, Copy)]
struct Fit {
    rms: f64,
    scale: f64,
}

#[derive(Debug, Clone, Copy)]
struct Candidate {
    source: Source,
    /// Source position of the newest history sample.
    end: f64,
    stretch: f64,
    fit: Fit,
}

/// A search for the rider's place on the known roads, spread over ticks.
#[derive(Debug, Clone)]
struct Scan {
    /// The recent grades searched for, oldest first.
    history: Vec<f64>,
    /// The ride sample of the newest grade in `history`.
    newest: usize,
    /// Samples of this ride searchable as an earlier lap.
    lap_end: usize,
    /// RMS error (%) allowed to place the rider.
    limit: f64,
    /// Where the coarse pass stands: source (stored routes, then this ride), stretch, and the
    /// next end position; `None` for the first of its stretch.
    source: usize,
    stretch: usize,
    end: Option<f64>,
    /// The best fit per stretch of road of the source being scanned.
    places: Vec<Option<Candidate>>,
    /// The best fit per stretch of road of the sources done.
    found: Vec<Candidate>,
}

/// Follows the rider along the virtual road and knows what comes next.
#[derive(Debug, Clone)]
pub struct Tracker {
    routes: Vec<Profile>,
    rider: Rider,
    road: Option<Road>,
    road_age_s: f64,
    power_w: f64,
    /// This ride, as ridden so far.
    ride: Vec<i16>,
    /// For each sample of the ride, whether it lay on a known road (a stored route or an
    /// earlier lap): only the rest is new road.
    covered: Vec<bool>,
    ridden_m: f64,
    fix: Option<Fix>,
    /// A place found once, waiting for the next search to confirm it.
    pending: Option<Fix>,
    /// The search under way, while the rider is not placed.
    scan: Option<Scan>,
    /// Grades compared per tick while searching.
    search_budget: usize,
    since_match_s: f64,
}

impl Tracker {
    pub fn new(routes: Vec<Profile>, mass_kg: f64) -> Self {
        Self {
            routes: routes
                .into_iter()
                .filter(|r| !r.grades.is_empty())
                .collect(),
            rider: Rider::new(mass_kg),
            road: None,
            road_age_s: 0.0,
            power_w: 0.0,
            ride: Vec::new(),
            covered: Vec::new(),
            ridden_m: 0.0,
            fix: None,
            pending: None,
            scan: None,
            search_budget: SEARCH_BUDGET,
            since_match_s: 0.0,
        }
    }

    /// The app sent its road simulation.
    pub fn set_road(&mut self, road: Road) {
        self.road = Some(road);
        self.road_age_s = 0.0;
    }

    /// The app left road simulation (ERG, reset): the road is unknown until it sends a grade.
    pub fn clear_road(&mut self) {
        self.road = None;
    }

    pub fn set_power(&mut self, power_w: f64) {
        self.power_w = power_w;
    }

    pub fn ridden_m(&self) -> f64 {
        self.ridden_m
    }

    /// Advance the virtual rider by `dt_s` seconds. Short however many routes are stored: a
    /// long search goes on over the next ticks.
    pub fn tick(&mut self, dt_s: f64) {
        let Some(road) = self.road else {
            return;
        };
        self.road_age_s += dt_s;
        if self.road_age_s > ROAD_MAX_AGE_S {
            // Paused or out of road simulation: stay put, the position still holds.
            self.road = None;
            return;
        }
        let metres = self.rider.ride(self.power_w, &road, dt_s);
        self.ridden_m += metres;
        while (self.ride.len() + 1) as f64 * STEP_M <= self.ridden_m {
            self.ride.push(centi(road.grade_percent));
            self.covered.push(self.fix.is_some());
        }
        if let Some(fix) = &mut self.fix {
            fix.pos += metres / STEP_M * fix.stretch;
            fix.held_m += metres;
        }
        if let Some(pending) = &mut self.pending {
            pending.pos += metres / STEP_M * pending.stretch;
        }
        if let Some(fix) = self.fix
            && fix.pos >= self.grades(fix.source).len() as f64
        {
            self.fix = None;
        }
        self.since_match_s += dt_s;
        if self.fix.is_some() {
            if self.since_match_s >= CHECK_EVERY_S {
                self.since_match_s = 0.0;
                self.check_fix();
            }
            return;
        }
        if self.scan.is_none() && self.since_match_s >= SEARCH_EVERY_S {
            self.since_match_s = 0.0;
            self.scan = self.start_scan();
        }
        self.advance_scan(self.search_budget);
    }

    /// The next `length_m` metres; `None` without a current road simulation.
    pub fn ahead(&self, length_m: f64) -> Option<RoadAhead> {
        let road = self.road?;
        let current = road.grade_percent as f32;
        let mut ahead = RoadAhead {
            route: None,
            grades: vec![current],
            length_m,
            ridden_m: self.ridden_m,
        };
        if let Some(fix) = self.fix.filter(|f| f.held_m >= PROBATION_M) {
            let grades = self.grades(fix.source);
            let count = (length_m / STEP_M).ceil() as usize;
            ahead.route = Some(match fix.source {
                Source::Route(i) => self.routes[i].name.clone(),
                Source::ThisRide => "earlier lap".into(),
            });
            ahead.grades = (0..count)
                .map_while(|k| grade_at(grades, fix.pos + k as f64))
                .map(|g| (g * fix.scale) as f32)
                .collect();
            // Spaced in the source's metres (a ride file's are the app's own); starts from the
            // grade actually under the wheel.
            match ahead.grades.first_mut() {
                Some(first) => *first = current,
                None => ahead.grades.push(current),
            }
        }
        Some(ahead)
    }

    /// The parts of this ride on roads not known yet (neither on a stored route nor on an
    /// earlier lap), as new routes; only parts long enough to place the rider on later. More
    /// than one part get numbered names.
    pub fn finish(&self, name: impl Into<String>) -> Vec<Profile> {
        let name = name.into();
        let mut parts = Vec::new();
        let mut start = None;
        for (k, &known) in self.covered.iter().chain([&true]).enumerate() {
            match (known, start) {
                (false, None) => start = Some(k),
                (true, Some(s)) => {
                    if (k - s) as f64 * STEP_M >= MIN_ROUTE_M {
                        parts.push(&self.ride[s..k]);
                    }
                    start = None;
                }
                _ => {}
            }
        }
        let numbered = parts.len() > 1;
        parts
            .into_iter()
            .zip(1..)
            .map(|(part, i)| {
                let name = if numbered {
                    format!("{name}, part {i}")
                } else {
                    name.clone()
                };
                Profile::from_grades(name, soften(part))
            })
            .collect()
    }

    fn grades(&self, source: Source) -> &[i16] {
        match source {
            Source::Route(i) => &self.routes[i].grades,
            Source::ThisRide => &self.ride,
        }
    }

    /// Where a search may place the rider: earlier laps only up to `lap_end`, well behind the
    /// history searched for.
    fn searchable(&self, source: Source, lap_end: usize) -> &[i16] {
        match source {
            Source::Route(i) => &self.routes[i].grades,
            Source::ThisRide => &self.ride[..lap_end.min(self.ride.len())],
        }
    }

    /// The `i`th source a search looks at: the stored routes, then this ride.
    fn source(&self, i: usize) -> Source {
        if i < self.routes.len() {
            Source::Route(i)
        } else {
            Source::ThisRide
        }
    }

    /// The rider's position in ridden samples.
    fn here(&self) -> f64 {
        self.ridden_m / STEP_M
    }

    /// The last `n` samples of this ride (fewer early on), in percent.
    fn history(&self, n: usize) -> Vec<f64> {
        let start = self.ride.len().saturating_sub(n);
        self.ride[start..]
            .iter()
            .map(|&g| f64::from(g) / 100.0)
            .collect()
    }

    /// Check the held position nearby: a shorter stretch will do and the difference between
    /// the app's speed and the model's matters less.
    fn check_fix(&mut self) {
        let (Some(fix), Some(newest)) = (self.fix, self.ride.len().checked_sub(1)) else {
            return;
        };
        // Ridden samples from the newest sample to the rider.
        let lead = self.here() - newest as f64;
        let history = self.history(CHECK_WINDOW);
        let end = fix.pos - lead * fix.stretch;
        match self.check(&history, fix, end) {
            Some(c) if c.fit.rms <= allowed(&history, KEEP_RMS) => {
                self.fix = Some(Fix {
                    pos: c.end + lead * c.stretch,
                    stretch: c.stretch,
                    scale: c.fit.scale,
                    misses: 0,
                    ..fix
                });
            }
            _ if fix.misses + 1 >= MAX_MISSES => self.fix = None,
            _ => {
                self.fix = Some(Fix {
                    misses: fix.misses + 1,
                    ..fix
                });
            }
        }
    }

    /// A new search from the shortest recent stretch with enough rises and dips to be told
    /// apart; `None`, and the place found last forgotten, without one.
    fn start_scan(&mut self) -> Option<Scan> {
        let newest = self.ride.len().checked_sub(1)?;
        let Some(history) = (MIN_WINDOW..=WINDOW.min(self.ride.len()))
            .step_by(20)
            .map(|n| self.history(n))
            .find(|h| relief(h) >= MIN_RELIEF && turns(h) >= MIN_TURNS)
        else {
            self.pending = None;
            return None;
        };
        Some(Scan {
            lap_end: self.ride.len().saturating_sub(history.len() + LAP_GAP),
            limit: allowed(&history, PLACE_RMS),
            history,
            newest,
            source: 0,
            stretch: 0,
            end: None,
            places: Vec::new(),
            found: Vec::new(),
        })
    }

    /// Go on with the search's coarse pass for about `budget` grades: the scale left at 1,
    /// keeping the best of each stretch of road, fits that cannot come near the limit given
    /// up early. Places the rider once every source is done.
    fn advance_scan(&mut self, budget: usize) {
        let Some(mut scan) = self.scan.take() else {
            return;
        };
        let n = scan.history.len();
        let bound = UNIQUE_RATIO * scan.limit * 1.5;
        let mut work = 0;
        let done = 'sources: loop {
            if scan.source > self.routes.len() {
                break true;
            }
            let source = self.source(scan.source);
            let grades = self.searchable(source, scan.lap_end);
            if grades.len() >= n {
                if scan.places.is_empty() {
                    scan.places = vec![None; (grades.len() as f64 / DISTINCT).ceil() as usize + 1];
                }
                while let Some(&stretch) = STRETCHES.get(scan.stretch) {
                    let mut end = scan.end.unwrap_or((n - 1) as f64 * stretch);
                    while end < grades.len() as f64 {
                        if work >= budget {
                            scan.end = Some(end);
                            break 'sources false;
                        }
                        if let Some(rms) =
                            coarse_rms(&scan.history, grades, end, stretch, bound, &mut work)
                            && let Some(slot) = scan.places.get_mut((end / DISTINCT) as usize)
                        {
                            keep_best(
                                slot,
                                Candidate {
                                    source,
                                    end,
                                    stretch,
                                    fit: Fit { rms, scale: 1.0 },
                                },
                            );
                        }
                        end += 2.0;
                    }
                    scan.stretch += 1;
                    scan.end = None;
                }
                scan.found.extend(scan.places.drain(..).flatten());
            }
            scan.source += 1;
            scan.stretch = 0;
        };
        if done {
            self.place(scan);
        } else {
            self.scan = Some(scan);
        }
    }

    /// The coarse pass is done: the place found is shown once a second search lands where
    /// this one has moved to.
    fn place(&mut self, mut scan: Scan) {
        let pending = self.pending.take();
        scan.found.sort_by(|a, b| a.fit.rms.total_cmp(&b.fit.rms));
        let Some(c) = self.best_place(&scan) else {
            return;
        };
        // Ridden samples from the history's newest sample to the rider, who rode on during the
        // search.
        let lead = self.here() - scan.newest as f64;
        let found = Fix {
            source: c.source,
            pos: c.end + lead * c.stretch,
            stretch: c.stretch,
            scale: c.fit.scale,
            misses: 0,
            held_m: 0.0,
            from: scan.newest + 1 - scan.history.len(),
        };
        match pending.filter(|p| p.source == found.source && (p.pos - found.pos).abs() <= CONFIRM) {
            Some(p) => {
                // The road both searches matched is known road too, not new.
                for known in &mut self.covered[p.from.min(found.from)..] {
                    *known = true;
                }
                self.fix = Some(found);
            }
            None => self.pending = Some(found),
        }
    }

    /// Best place on any known road within the search's limit (RMS, %), if it is clearly the
    /// one or every close rival leads to the same road. `scan.found` is sorted, best first.
    fn best_place(&self, scan: &Scan) -> Option<Candidate> {
        let history = &scan.history;
        let first = *scan.found.first()?;
        let best = self.refine(history, first, scan.lap_end)?;
        let squeezed = best.fit.scale <= SCALES.0 + 1e-9 || best.fit.scale >= SCALES.1 - 1e-9;
        if best.fit.rms > scan.limit || squeezed {
            return None;
        }
        let rivals = scan
            .found
            .iter()
            .filter(|c| c.source != first.source || (c.end - first.end).abs() > 1.5 * DISTINCT)
            .take(3)
            .filter_map(|&c| self.refine(history, c, scan.lap_end));
        for rival in rivals {
            if rival.fit.rms < UNIQUE_RATIO * best.fit.rms && !self.same_road(best, rival) {
                return None;
            }
        }
        Some(best)
    }

    /// Best fit near the held position.
    fn check(&self, history: &[f64], fix: Fix, end: f64) -> Option<Candidate> {
        let grades = self.grades(fix.source);
        let mut best: Option<Candidate> = None;
        for stretch in [-0.02, 0.0, 0.02].map(|d| fix.stretch + d) {
            let mut e = end - LOCAL;
            while e <= end + LOCAL {
                if let Some(fit) = fit(history, grades, e, stretch, fix.source) {
                    keep_best(
                        &mut best,
                        Candidate {
                            source: fix.source,
                            end: e,
                            stretch,
                            fit,
                        },
                    );
                }
                e += 0.5;
            }
        }
        best
    }

    fn refine(&self, history: &[f64], c: Candidate, lap_end: usize) -> Option<Candidate> {
        let grades = self.searchable(c.source, lap_end);
        let mut best = None;
        for stretch in [-0.02, 0.0, 0.02].map(|d| c.stretch + d) {
            let mut end = c.end - 3.0;
            while end <= c.end + 3.0 {
                if let Some(fit) = fit(history, grades, end, stretch, c.source) {
                    keep_best(
                        &mut best,
                        Candidate {
                            end,
                            stretch,
                            fit,
                            ..c
                        },
                    );
                }
                end += 0.5;
            }
        }
        best
    }

    /// Whether two places lead to the same next 500 m.
    fn same_road(&self, a: Candidate, b: Candidate) -> bool {
        let (ga, gb) = (self.grades(a.source), self.grades(b.source));
        let (mut sum, mut n) = (0.0, 0);
        for k in 1..=100 {
            let k = f64::from(k);
            let (Some(x), Some(y)) = (
                grade_at(ga, a.end + k * a.stretch),
                grade_at(gb, b.end + k * b.stretch),
            ) else {
                break;
            };
            sum += (x * a.fit.scale - y * b.fit.scale).powi(2);
            n += 1;
        }
        n >= 20 && (sum / f64::from(n)).sqrt() < SAME_ROAD
    }
}

/// RMS error (%) allowed for `history` under `l`.
fn allowed(history: &[f64], l: Limit) -> f64 {
    (l.share * relief(history)).min(l.cap).max(l.floor)
}

/// A ride's grades in percent, softened: the app's grade arrives about once a second, so it
/// steps between readings.
fn soften(ride: &[i16]) -> impl Iterator<Item = f64> + '_ {
    let last = ride.len().saturating_sub(1);
    (0..ride.len()).map(move |k| {
        let (lo, hi) = (k.saturating_sub(1), (k + 1).min(last));
        ride[lo..=hi].iter().map(|&g| f64::from(g)).sum::<f64>() / (hi - lo + 1) as f64 / 100.0
    })
}

fn keep_best(slot: &mut Option<Candidate>, c: Candidate) {
    if slot.is_none_or(|b| c.fit.rms < b.fit.rms) {
        *slot = Some(c);
    }
}

/// Changes between rising and falling grade, ignoring wobbles below [`TURN`].
fn turns(grades: &[f64]) -> usize {
    let last = grades.len().saturating_sub(1);
    let smooth = (0..=last).map(|k| {
        let (lo, hi) = (k.saturating_sub(4), (k + 4).min(last));
        grades[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
    });
    let (mut count, mut extreme, mut rising) = (0, None::<f64>, None::<bool>);
    for g in smooth {
        let Some(e) = extreme else {
            extreme = Some(g);
            continue;
        };
        match rising {
            Some(true) if g > e => extreme = Some(g),
            Some(false) if g < e => extreme = Some(g),
            _ if (g - e).abs() >= TURN => {
                let up = g > e;
                if rising.is_some_and(|r| r != up) {
                    count += 1;
                }
                rising = Some(up);
                extreme = Some(g);
            }
            None => {}
            _ => {}
        }
    }
    count
}

/// Standard deviation of the grades.
fn relief(grades: &[f64]) -> f64 {
    let n = grades.len() as f64;
    let mean = grades.iter().sum::<f64>() / n;
    (grades.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / n).sqrt()
}

/// How well `history` (oldest first) lies on `grades` with its newest sample at `end` and
/// samples `stretch` apart. Earlier laps of this ride keep their grade scale.
fn fit(history: &[f64], grades: &[i16], end: f64, stretch: f64, source: Source) -> Option<Fit> {
    fit_every(history, grades, end, stretch, source, 1)
}

/// RMS error (%) of every fourth sample with the grade scale left at 1; `None` as soon as it
/// cannot stay under `bound`, or when the history does not fit on `grades` there. Adds the
/// grades compared to `work`.
fn coarse_rms(
    history: &[f64],
    grades: &[i16],
    end: f64,
    stretch: f64,
    bound: f64,
    work: &mut usize,
) -> Option<f64> {
    const EVERY: usize = 4;
    *work += 1;
    let start = end - (history.len().checked_sub(1)? as f64) * stretch;
    if start < 0.0 || end > (grades.len().checked_sub(1)? as f64) {
        return None;
    }
    let points = history.len().div_ceil(EVERY) as f64;
    let most = bound * bound * points;
    let mut sum = 0.0;
    for (i, h) in history.iter().enumerate().step_by(EVERY) {
        *work += 1;
        sum += (h - grade_at(grades, start + i as f64 * stretch)?).powi(2);
        if sum > most {
            return None;
        }
    }
    Some((sum / points).sqrt())
}

fn fit_every(
    history: &[f64],
    grades: &[i16],
    end: f64,
    stretch: f64,
    source: Source,
    every: usize,
) -> Option<Fit> {
    if grades.len() < 2 || history.is_empty() {
        return None;
    }
    let last = (history.len() - 1) as f64;
    let start = end - last * stretch;
    if start < 0.0 || end > (grades.len() - 1) as f64 {
        return None;
    }
    let pairs = || {
        history
            .iter()
            .enumerate()
            .step_by(every)
            .map(move |(i, &h)| {
                let c = grade_at(grades, start + i as f64 * stretch).unwrap_or(0.0);
                (h, c)
            })
    };
    let scale = match source {
        Source::ThisRide => 1.0,
        Source::Route(_) => {
            let (hc, cc) = pairs().fold((0.0, 0.0), |(hc, cc), (h, c)| (hc + h * c, cc + c * c));
            if cc > 1e-6 {
                (hc / cc).clamp(SCALES.0, SCALES.1)
            } else {
                1.0
            }
        }
    };
    let (sum, n) = pairs().fold((0.0, 0.0), |(s, n), (h, c)| {
        (s + (h - scale * c).powi(2), n + 1.0)
    });
    Some(Fit {
        rms: (sum / n).sqrt(),
        scale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAT: Road = Road {
        grade_percent: 0.0,
        wind_mps: 0.0,
        crr: 0.004,
        cw: 0.51,
    };

    /// Rolling hills from a fixed seed: bumps of 1-6 % over 200-800 m, some descents.
    fn hills(name: &str, seed: u64, length_m: f64) -> Profile {
        let mut state = seed;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut grades = Vec::new();
        while (grades.len() as f64) * STEP_M < length_m {
            let len = (40.0 + next() * 120.0) as usize;
            let peak = next() * 9.0 - 3.0;
            for k in 0..len {
                let x = k as f64 / len as f64;
                grades.push(peak * (std::f64::consts::PI * x).sin());
            }
        }
        Profile::from_grades(name, grades)
    }

    fn road(grade_percent: f64) -> Road {
        Road {
            grade_percent,
            ..FLAT
        }
    }

    /// Ride `route` as the app would: its own rider (different mass) moves along the route and
    /// the grade under it is sent once a second. Returns the tracker and the app's position.
    struct App<'a> {
        route: &'a Profile,
        rider: Rider,
        at_m: f64,
        /// Share of the map grade the app sends.
        share: f64,
    }

    impl App<'_> {
        fn grade(&self) -> f64 {
            grade_at(&self.route.grades, self.at_m / STEP_M).unwrap_or(0.0)
        }

        /// One second: the app moves, sends the grade, the tracker runs four ticks.
        fn second(&mut self, tracker: &mut Tracker, power_w: f64) {
            self.at_m += self.rider.ride(power_w, &road(self.grade()), 1.0);
            tracker.set_road(road(self.grade() * self.share));
            tracker.set_power(power_w);
            for _ in 0..4 {
                tracker.tick(0.25);
            }
        }
    }

    fn app(route: &Profile) -> App<'_> {
        App {
            route,
            rider: Rider::new(76.0),
            at_m: 0.0,
            share: 1.0,
        }
    }

    /// RMS difference between what the tracker expects and the route itself, over `count`
    /// samples ahead of the app.
    fn ahead_error(tracker: &Tracker, app: &App<'_>, length_m: f64) -> Option<f64> {
        let ahead = tracker.ahead(length_m)?;
        ahead.route.as_ref()?;
        let n = ahead.grades.len().min((length_m / STEP_M) as usize);
        let sum: f64 = (1..n)
            .map(|k| {
                let truth = grade_at(&app.route.grades, app.at_m / STEP_M + k as f64)
                    .unwrap_or(0.0)
                    * app.share;
                (f64::from(ahead.grades[k]) - truth).powi(2)
            })
            .sum();
        Some((sum / (n - 1) as f64).sqrt())
    }

    #[test]
    fn profile_from_points_has_the_file_grades() {
        // 1 km at 5 %, then 500 m down at 4 %, with points every 23 m.
        let points: Vec<(f64, f64)> = (0..=65)
            .map(|i| {
                let d = f64::from(i) * 23.0;
                let a = if d <= 1000.0 {
                    d * 0.05
                } else {
                    50.0 - (d - 1000.0) * 0.04
                };
                (d, a)
            })
            .collect();
        let p = Profile::from_points("test", &points).unwrap_or_else(|| panic!("profile"));
        assert_eq!(p.grades.len(), 299);
        assert_eq!(p.grades[100], 500);
        assert_eq!(p.grades[250], -400);
        // Smoothing rounds the summit off a little.
        assert!((p.climb_m() - 50.0).abs() < 2.0, "{}", p.climb_m());
        assert_eq!(Profile::from_points("x", &[(0.0, 1.0), (3.0, 1.0)]), None);
        assert_eq!(Profile::from_points("x", &[]), None);
    }

    #[test]
    fn rider_speeds_are_plausible() {
        let mut r = Rider::new(84.0);
        for _ in 0..120 {
            r.ride(250.0, &FLAT, 1.0);
        }
        let flat_kmh = r.speed_mps * 3.6;
        assert!((34.0..40.0).contains(&flat_kmh), "{flat_kmh}");
        for _ in 0..120 {
            r.ride(250.0, &road(8.0), 1.0);
        }
        let climb_kmh = r.speed_mps * 3.6;
        assert!((10.0..14.0).contains(&climb_kmh), "{climb_kmh}");
        for _ in 0..60 {
            r.ride(0.0, &road(-6.0), 1.0);
        }
        assert!(r.speed_mps * 3.6 > 40.0, "coasting downhill");
        let mut stopped = Rider::new(84.0);
        assert_eq!(stopped.ride(0.0, &road(5.0), 10.0), 0.0);
    }

    #[test]
    fn finds_the_rider_on_a_known_route_and_sees_ahead() {
        let route = hills("Known loop", 7, 8000.0);
        let other = hills("Other road", 99, 8000.0);
        let mut tracker = Tracker::new(vec![other, route.clone()], 84.0);
        let mut app = app(&route);
        // Start somewhere in the middle of the route.
        app.at_m = 2500.0;
        let mut placed_at = None;
        for second in 0..600 {
            app.second(&mut tracker, 230.0);
            if placed_at.is_none() && tracker.ahead(200.0).and_then(|a| a.route).is_some() {
                placed_at = Some((second, app.at_m - 2500.0));
            }
        }
        let (_, metres) = placed_at.unwrap_or_else(|| panic!("never placed"));
        assert!(metres < 2500.0, "placed after {metres} m");
        let ahead = tracker.ahead(200.0).unwrap_or_else(|| panic!("road"));
        assert_eq!(ahead.route.as_deref(), Some("Known loop"));
        assert_eq!(ahead.grades.len(), 40);
        let error = ahead_error(&tracker, &app, 200.0).unwrap_or(f64::MAX);
        assert!(error < 0.8, "ahead off by {error} %");
    }

    #[test]
    fn slightly_scaled_grades_are_followed() {
        let route = hills("Known", 3, 6000.0);
        let mut tracker = Tracker::new(vec![route.clone()], 84.0);
        let mut app = app(&route);
        app.share = 1.08;
        for _ in 0..400 {
            app.second(&mut tracker, 230.0);
        }
        let error = ahead_error(&tracker, &app, 200.0).unwrap_or(f64::MAX);
        assert!(error < 0.5, "ahead off by {error} %");
    }

    #[test]
    fn an_unknown_road_is_not_mistaken_for_a_known_one() {
        let known = hills("Known", 1, 10_000.0);
        let unknown = hills("Unknown", 2, 6000.0);
        let mut tracker = Tracker::new(vec![known], 84.0);
        let mut app = app(&unknown);
        for _ in 0..500 {
            app.second(&mut tracker, 230.0);
            let ahead = tracker.ahead(200.0).unwrap_or_else(|| panic!("road"));
            assert_eq!(ahead.route, None, "false match at {} m", app.at_m);
            assert_eq!(ahead.grades.len(), 1);
        }
    }

    #[test]
    fn flat_roads_are_not_placed() {
        let flat = Profile::from_grades("Flat", vec![0.0; 2000]);
        let mut tracker = Tracker::new(vec![flat.clone()], 84.0);
        let mut app = app(&flat);
        for _ in 0..200 {
            app.second(&mut tracker, 200.0);
        }
        assert_eq!(tracker.ahead(100.0).and_then(|a| a.route), None);
    }

    #[test]
    fn the_second_lap_of_a_loop_is_known() {
        let lap = hills("Lap", 11, 5000.0);
        let twice = Profile::from_grades(
            "Two laps",
            lap.grades
                .iter()
                .chain(&lap.grades)
                .map(|&g| f64::from(g) / 100.0),
        );
        let mut tracker = Tracker::new(vec![], 84.0);
        let mut app = app(&twice);
        let mut first_lap_route = None;
        while app.at_m < 9500.0 {
            app.second(&mut tracker, 230.0);
            if app.at_m < 4900.0 {
                first_lap_route = first_lap_route.or(tracker.ahead(100.0).and_then(|a| a.route));
            }
        }
        assert_eq!(first_lap_route, None, "nothing known on the first lap");
        let ahead = tracker.ahead(200.0).unwrap_or_else(|| panic!("road"));
        assert_eq!(ahead.route.as_deref(), Some("earlier lap"));
        let error = ahead_error(&tracker, &app, 200.0).unwrap_or(f64::MAX);
        assert!(error < 0.8, "ahead off by {error} %");
    }

    #[test]
    fn two_copies_of_a_road_still_place_the_rider() {
        let route = hills("Copy", 5, 5000.0);
        let mut tracker = Tracker::new(vec![route.clone(), route.clone()], 84.0);
        let mut app = app(&route);
        for _ in 0..300 {
            app.second(&mut tracker, 230.0);
        }
        assert!(tracker.ahead(200.0).and_then(|a| a.route).is_some());
    }

    #[test]
    fn no_road_without_simulation_and_none_after_it_stops() {
        let mut tracker = Tracker::new(vec![], 84.0);
        assert_eq!(tracker.ahead(200.0), None);
        tracker.set_road(road(3.0));
        tracker.set_power(200.0);
        tracker.tick(1.0);
        let ahead = tracker.ahead(200.0).unwrap_or_else(|| panic!("road"));
        assert_eq!(ahead.grades, vec![3.0]);
        assert!(ahead.ridden_m > 0.0);
        for _ in 0..30 {
            tracker.tick(0.25);
        }
        assert_eq!(tracker.ahead(200.0), None, "stale road");
        let ridden = tracker.ridden_m();
        tracker.tick(10.0);
        assert_eq!(tracker.ridden_m(), ridden, "no distance without a road");
        tracker.set_road(road(1.0));
        tracker.clear_road();
        assert_eq!(tracker.ahead(200.0), None);
    }

    #[test]
    fn rides_are_kept_once() {
        let route = hills("Route", 21, 8000.0);
        let mut fresh = Tracker::new(vec![], 84.0);
        let mut a = app(&route);
        while a.at_m < 7000.0 {
            a.second(&mut fresh, 230.0);
        }
        let kept = match fresh.finish("New road").as_slice() {
            [one] => one.clone(),
            other => panic!("one route kept, not {}", other.len()),
        };
        assert_eq!(kept.name, "New road");
        assert!(kept.length_m() > MIN_ROUTE_M);
        // Ridden again with the new route known: not stored a second time.
        let mut again = Tracker::new(vec![kept], 84.0);
        let mut b = app(&route);
        while b.at_m < 7000.0 {
            b.second(&mut again, 230.0);
        }
        assert_eq!(again.finish("Twice"), vec![]);
        assert_eq!(Tracker::new(vec![], 84.0).finish("Empty"), vec![]);
    }

    /// Ride `route` from its start to `metres` with `routes` stored; what the ride stores.
    fn stored_after(routes: Vec<Profile>, route: &Profile, metres: f64) -> Vec<Profile> {
        let mut tracker = Tracker::new(routes, 84.0);
        let mut a = app(route);
        while a.at_m < metres {
            a.second(&mut tracker, 230.0);
        }
        tracker.finish("Ride")
    }

    fn joined(name: &str, parts: &[&Profile]) -> Profile {
        Profile::from_grades(
            name,
            parts
                .iter()
                .flat_map(|p| p.grades.iter().map(|&g| f64::from(g) / 100.0)),
        )
    }

    #[test]
    fn only_the_new_road_of_a_ride_is_stored() {
        let known = hills("Known", 31, 8000.0);
        let new = hills("New", 32, 5000.0);
        let ride = joined("Known then new", &[&known, &new]);
        let stored = stored_after(vec![known], &ride, 12_900.0);
        let [part] = stored.as_slice() else {
            panic!("one new road, not {}", stored.len());
        };
        assert_eq!(part.name, "Ride");
        // The new 5 km, give or take the few seconds the old place holds on the new road.
        assert!(
            (4500.0..5000.0).contains(&part.length_m()),
            "{} m",
            part.length_m()
        );
    }

    #[test]
    fn a_loop_is_stored_once() {
        let lap = hills("Lap", 33, 5000.0);
        let laps = joined("Three laps", &[&lap, &lap, &lap]);
        let stored = stored_after(vec![], &laps, 14_900.0);
        let [part] = stored.as_slice() else {
            panic!("one new road, not {}", stored.len());
        };
        // The first lap, and the start of the second until it was recognized.
        assert!(
            (5000.0..7000.0).contains(&part.length_m()),
            "{} m",
            part.length_m()
        );
    }

    #[test]
    fn new_roads_apart_are_stored_apart() {
        let (a, known, b) = (
            hills("A", 34, 4000.0),
            hills("Known", 35, 6000.0),
            hills("B", 36, 4000.0),
        );
        let ride = joined("A, known, B", &[&a, &known, &b]);
        let stored = stored_after(vec![known], &ride, 13_900.0);
        let names: Vec<&str> = stored.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Ride, part 1", "Ride, part 2"]);
    }

    #[test]
    fn a_long_search_is_spread_over_ticks() {
        let route = hills("Known", 41, 8000.0);
        let other = hills("Other", 42, 8000.0);
        let mut tracker = Tracker::new(vec![other, route.clone()], 84.0);
        // As if many routes were stored: each search needs many ticks.
        tracker.search_budget = 5000;
        let mut a = app(&route);
        let (mut spread, mut placed) = (false, false);
        while a.at_m < 7500.0 && !placed {
            a.second(&mut tracker, 230.0);
            spread |= tracker.scan.is_some();
            placed = tracker.ahead(200.0).and_then(|r| r.route).as_deref() == Some("Known");
        }
        assert!(spread, "every search fit in one tick");
        assert!(placed, "never placed");
    }

    #[test]
    fn heights_add_up_the_grades() {
        let ahead = RoadAhead {
            route: None,
            grades: vec![2.0, 4.0, -2.0],
            length_m: 15.0,
            ridden_m: 0.0,
        };
        let h = ahead.heights_m();
        assert!(
            (h[0] - 0.1).abs() < 1e-6 && (h[1] - 0.3).abs() < 1e-6 && (h[2] - 0.2).abs() < 1e-6
        );
    }

    #[test]
    fn profiles_round_trip_as_json() {
        let p = hills("Saved", 4, 500.0);
        let json = serde_json::to_string(&p).unwrap_or_default();
        let back: Profile = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(back, p);
    }
}

//! Turns saved runs into one self-contained web page (`dirt-triggers --runs`).
//!
//! Each run is resampled to one row every few metres of stage, so two runs line up by where
//! the car was, not by when. The page does the comparing; this file only prepares the rows.
use std::fmt::Write as _;
use std::path::Path;

use crate::gamedata;
use crate::whichcar::{self, Drive, Slip};
use crate::recorder::{self, field, FINISH_SLACK, F_TRACK_LENGTH, F_Z, PACKET};

const TEMPLATE: &str = include_str!("report.html");

const F_X: usize = 4;
const F_SPEED: usize = 7;
const F_WHEELS: usize = 25;
const F_THROTTLE: usize = 29;
const F_STEER: usize = 30;
const F_BRAKE: usize = 31;
const F_GEAR: usize = 33;
const F_SECTOR: usize = 48;

/// Where a run comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Source {
    #[default]
    Recorded,
    /// The game's own ghost. Unless `timed`, only its path and its stage time are right.
    Ghost { timed: bool },
}

#[derive(Debug, Default)]
pub struct Run {
    pub source: Source,
    pub id: String,
    pub car: String,
    pub class: String,
    /// The cars it can be, if that is not certain.
    pub maybe: Vec<String>,
    pub track: String,
    pub length: f32,
    pub finished: bool,
    /// Stage clock at the last row: the stage time if finished.
    pub time: f32,
    /// Stage clock at the last packet. Rows stop up to one step short of the finish.
    pub clock_end: f32,
    pub distance: f32,
    pub step: f32,
    pub t: Vec<f32>,
    pub speed: Vec<f32>,
    /// Slowest speed since the previous row: a dead stop happens between two rows.
    pub slowest: Vec<f32>,
    pub throttle: Vec<f32>,
    pub brake: Vec<f32>,
    pub steer: Vec<f32>,
    pub gear: Vec<f32>,
    pub x: Vec<f32>,
    pub z: Vec<f32>,
    pub spin: Vec<f32>,
    pub lock: Vec<f32>,
    /// (stage clock, metres) at each split.
    pub splits: Vec<(f32, f32)>,
}

pub fn load(path: &Path) -> Option<Run> {
    let body = recorder::read(path)?;
    let packets: Vec<&[u8]> = body.chunks_exact(PACKET).collect();
    let first = *packets.first()?;
    let last = *packets.last()?;
    let length = field(first, F_TRACK_LENGTH);
    // The stage clock is the better time base; fall back to the session clock if it does not run.
    let stage_clock = field(last, recorder::F_LAP_TIME) - field(first, recorder::F_LAP_TIME) > 1.0;
    let t0 = field(first, recorder::F_RUN_TIME);
    let time = |p: &[u8]| if stage_clock { field(p, recorder::F_LAP_TIME) } else { field(p, recorder::F_RUN_TIME) - t0 };

    let mut run = Run {
        id: recorder::id(path),
        track: gamedata::stage_name(length, field(first, F_Z)),
        length,
        step: if length > 15000.0 { 10.0 } else { 5.0 },
        ..Run::default()
    };
    let end = if length > 0.0 { length } else { f32::MAX };
    let mut mark = 0.0f32;
    let mut prev: Option<&[u8]> = None;
    let (mut spun, mut locked) = (false, false);
    let mut slowest = f32::MAX;
    let mut slip = Slip::NONE;
    for p in &packets {
        slip.feed(p);
        let d = field(p, recorder::F_DISTANCE);
        if prev.is_some_and(|q| field(p, F_SECTOR) > field(q, F_SECTOR)) {
            run.splits.push((time(p), d));
        }
        let speed = field(p, F_SPEED).abs();
        let w = [field(p, F_WHEELS), field(p, F_WHEELS + 1), field(p, F_WHEELS + 2), field(p, F_WHEELS + 3)].map(f32::abs);
        let fastest = w.iter().fold(0.0f32, |a, b| a.max(*b));
        spun |= field(p, F_THROTTLE) > 0.2 && fastest > 2.0 && (fastest - speed) / speed.max(2.0) > 0.35;
        slowest = slowest.min(speed * 3.6);
        locked |= field(p, F_BRAKE) > 0.05 && speed > 3.0 && 1.0 - w[2].min(w[3]) / speed > 0.25;
        // Rows are taken the first time the car reaches each mark, so reversing after a crash
        // shows up as lost time and not as a second pass.
        while d >= mark && mark <= end {
            let k = match prev {
                Some(q) if d > field(q, recorder::F_DISTANCE) => ((mark - field(q, recorder::F_DISTANCE)) / (d - field(q, recorder::F_DISTANCE))).clamp(0.0, 1.0),
                _ => 1.0,
            };
            let q = prev.unwrap_or(p);
            let mix = |i: usize| field(q, i) + (field(p, i) - field(q, i)) * k;
            run.t.push(time(q) + (time(p) - time(q)) * k);
            run.speed.push(mix(F_SPEED).abs() * 3.6);
            run.slowest.push(slowest.min(mix(F_SPEED).abs() * 3.6));
            slowest = speed * 3.6;
            run.x.push(mix(F_X));
            run.z.push(mix(F_Z));
            run.throttle.push(field(p, F_THROTTLE).clamp(0.0, 1.0) * 100.0);
            run.brake.push(field(p, F_BRAKE).clamp(0.0, 1.0) * 100.0);
            run.steer.push(field(p, F_STEER).clamp(-1.0, 1.0) * 100.0);
            run.gear.push(field(p, F_GEAR));
            run.spin.push(spun as u8 as f32);
            run.lock.push(locked as u8 as f32);
            (spun, locked) = (false, false);
            mark += run.step;
        }
        prev = Some(p);
    }
    if run.t.len() < 4 {
        return None;
    }
    run.distance = (run.t.len() - 1) as f32 * run.step;
    run.finished = length > 0.0 && run.distance >= length - FINISH_SLACK;
    run.time = *run.t.last()?;
    run.clock_end = time(last);
    let drive = Drive { id: &run.id, packet: first, slip, stage: &run.track, time: run.finished.then_some(run.clock_end) };
    let car = whichcar::name(path.parent().unwrap_or(Path::new("")), &drive);
    (run.car, run.class, run.maybe) = (car.name, car.class, car.maybe);
    Some(run)
}

pub(crate) fn text(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) fn numbers(out: &mut String, name: &str, v: &[f32], decimals: usize) {
    let _ = write!(out, ",\"{name}\":[");
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let s = format!("{x:.decimals$}");
        let s = if decimals > 0 { s.trim_end_matches('0').trim_end_matches('.') } else { s.as_str() };
        out.push_str(if s == "-0" || s.is_empty() { "0" } else { s });
    }
    out.push(']');
}

pub fn json(runs: &[Run]) -> String {
    let mut out = String::from("[");
    for (i, r) in runs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        text(&mut out, &r.id);
        out.push_str(",\"car\":");
        text(&mut out, &r.car);
        out.push_str(",\"cls\":");
        text(&mut out, &r.class);
        out.push_str(",\"track\":");
        text(&mut out, &r.track);
        let _ = write!(out, ",\"len\":{:.1},\"fin\":{},\"time\":{:.3},\"dist\":{:.0},\"step\":{:.0}", r.length, r.finished, r.time, r.distance, r.step);
        numbers(&mut out, "t", &r.t, 2);
        numbers(&mut out, "v", &r.speed, 0);
        numbers(&mut out, "lo", &r.slowest, 0);
        numbers(&mut out, "th", &r.throttle, 0);
        numbers(&mut out, "br", &r.brake, 0);
        numbers(&mut out, "st", &r.steer, 0);
        numbers(&mut out, "g", &r.gear, 0);
        numbers(&mut out, "x", &r.x, 1);
        numbers(&mut out, "z", &r.z, 1);
        numbers(&mut out, "sp", &r.spin, 0);
        numbers(&mut out, "lk", &r.lock, 0);
        out.push('}');
    }
    out.push(']');
    out
}

/// All saved runs in `dir`, oldest first.
pub fn load_all(dir: &Path) -> Vec<Run> {
    recorder::list(dir).iter().filter_map(|p| load(p)).collect()
}

pub fn page(runs: &[Run]) -> String {
    TEMPLATE.replace("\"__RUNS__\"", &json(runs))
}

pub fn clock(seconds: f32) -> String {
    format!("{}:{:06.3}", (seconds / 60.0) as u32, seconds % 60.0)
}

/// A made-up 2 km stage for tests and the `fake_runs` example: a loop driven at `pace` times a base
/// speed, with a stop at `crash_at` metres, ending at `upto` metres.
#[doc(hidden)]
pub fn fake_run(pace: f32, crash_at: Option<f32>, upto: f32) -> Vec<u8> {
        const F_MAX_RPM: usize = 63;
        const F_IDLE_RPM: usize = 64;
        const F_MAX_GEARS: usize = 65;
        use crate::recorder::{F_DISTANCE, F_LAP_TIME, F_RUN_TIME};
        let mut out = recorder::MAGIC.to_vec();
        let length = 2000.0f32;
        let (mut d, mut t) = (0.0f32, 0.0f32);
        let dt = 1.0 / 40.0;
        let mut stopped = 0.0f32;
        while d < upto {
            let bend = (d / 2000.0 * std::f32::consts::TAU * 6.0).sin();
            let mut speed = (16.0 + 14.0 * (1.0 - bend.abs())) * pace;
            let mut brake = if bend.abs() > 0.8 { 0.7 } else { 0.0 };
            if let Some(c) = crash_at {
                if d >= c && stopped < 3.0 {
                    stopped += dt;
                    speed = 0.3;
                    brake = 0.0;
                }
            }
            t += dt;
            d += speed * dt;
            let a = d / length * std::f32::consts::TAU;
            let mut f = [0f32; 66];
            f[F_RUN_TIME] = 50.0 + t;
            f[F_LAP_TIME] = t;
            f[F_DISTANCE] = d;
            f[F_X] = a.cos() * 300.0 + (a * 5.0).sin() * 40.0;
            f[F_Z] = 121.7 + a.sin() * 300.0;
            f[F_SPEED] = speed;
            f[F_WHEELS..F_WHEELS + 4].copy_from_slice(&[speed; 4]);
            f[F_THROTTLE] = if brake > 0.0 { 0.0 } else { 1.0 };
            f[F_BRAKE] = brake;
            f[F_STEER] = bend * 0.6;
            f[F_GEAR] = (1.0 + speed / 8.0).floor();
            f[F_TRACK_LENGTH] = length;
            f[F_MAX_RPM] = 994.838;
            f[F_IDLE_RPM] = 125.664;
            f[F_MAX_GEARS] = 5.0;
            out.extend(f.iter().flat_map(|v| v.to_le_bytes()));
        }
        out
    }

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("dirt-triggers-runs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{name}.dtr"));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn a_finished_run_is_resampled_by_distance() {
        let r = load(&saved("20261226-120000", &fake_run(1.0, None, 2000.0))).unwrap();
        assert!(r.finished);
        assert_eq!(r.car, "Ford Escort Mk II");
        assert_eq!(r.class, "H2 RWD");
        assert_eq!(r.step, 5.0);
        assert_eq!(r.t.len(), 401);
        assert!(r.t.windows(2).all(|w| w[1] >= w[0]), "time must not go back");
        assert!((r.distance - 2000.0).abs() < 1.0);
        // 2 km at 16 to 30 m/s.
        assert!(r.time > 66.0 && r.time < 125.0, "{}", r.time);
        assert!(r.speed.iter().all(|v| *v > 50.0 && *v < 110.0));
    }

    #[test]
    fn a_crash_costs_time_and_an_unfinished_run_is_marked() {
        let clean = load(&saved("20261226-120100", &fake_run(1.0, None, 2000.0))).unwrap();
        let crash = load(&saved("20261226-120200", &fake_run(1.0, Some(900.0), 2000.0))).unwrap();
        assert!((crash.time - clean.time - 3.0).abs() < 0.3, "{} vs {}", crash.time, clean.time);
        assert!(crash.slowest.iter().any(|v| *v < 5.0), "the stop must be visible in the rows");
        assert!(clean.slowest.iter().all(|v| *v > 50.0));
        let dnf = load(&saved("20261226-120300", &fake_run(1.0, None, 1200.0))).unwrap();
        assert!(!dnf.finished);
        assert!((dnf.distance - 1200.0).abs() < 6.0);
    }

    #[test]
    fn the_page_carries_the_runs_as_json() {
        let r = load(&saved("20261226-120400", &fake_run(1.0, None, 400.0))).unwrap();
        let j = json(&[r]);
        assert!(j.starts_with("[{\"id\":\"20261226-120400\",\"car\":\"Ford Escort Mk II\""), "{}", &j[..80]);
        assert!(j.contains("\"fin\":false") && j.contains("\"th\":[") && j.ends_with("]}]"));
        assert!(!j.contains("NaN") && !j.contains("inf"));
        let html = page(&[]);
        assert!(html.contains("const RUNS = [];") && !html.contains("__RUNS__"));
    }

    #[test]
    fn stage_times_read_as_a_clock() {
        assert_eq!(clock(222.184), "3:42.184");
        assert_eq!(clock(59.5), "0:59.500");
    }
}

//! The game's own ghosts, copied out of its save into `ghosts.tsv` beside the runs whenever the
//! game has written it (`refresh`). They have the car's path and its times, but no speed, pedals
//! or gears.
//!
//! One line per ghost, fields separated by tabs: number, stage length, z of the start, car, class,
//! stage time, the day it was driven or saved (YYYY-MM-DD, or empty if not known), 1 if the times
//! along the way can be trusted, split times in seconds, and the path as `seconds x z metres` separated by semicolons.
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::gamedata;
use crate::recorder;
use crate::runs::{Run, Source};

pub const FILE: &str = "ghosts.tsv";

pub struct Ghost {
    pub run: Arc<Run>,
    pub start_z: f32,
    pub date: String,
}

impl Ghost {
    pub fn timed(&self) -> bool {
        self.run.source == Source::Ghost { timed: true }
    }
}

pub fn load(dir: &Path) -> Vec<Ghost> {
    fs::read_to_string(dir.join(FILE)).unwrap_or_default().lines().filter_map(parse).collect()
}

fn parse(line: &str) -> Option<Ghost> {
    let f: Vec<&str> = line.split('\t').collect();
    let &[number, length, start_z, car, class, time, date, timed, splits, path] = f.as_slice() else { return None };
    let (length, start_z, time): (f32, f32, f32) = (length.parse().ok()?, start_z.parse().ok()?, time.parse().ok()?);
    let numbers = |s: &str, by: char| s.split(by).map(|v| v.parse::<f32>().ok().filter(|v| v.is_finite())).collect::<Option<Vec<f32>>>();
    // Seconds, x, z, metres.
    let points = path.split(';').map(|p| numbers(p, ' ').and_then(|v| <[f32; 4]>::try_from(v).ok())).collect::<Option<Vec<_>>>()?;
    let number: u32 = number.parse().ok()?;
    if points.len() < 4 || !(1.0..100_000.0).contains(&length) {
        return None;
    }
    let step = if length > 15000.0 { 10.0 } else { 5.0 };
    let mut run = Run {
        id: format!("ghost-{number}"),
        car: car.into(),
        class: class.into(),
        track: gamedata::stage_name(length, start_z),
        length,
        finished: true,
        time,
        clock_end: time,
        step,
        source: Source::Ghost { timed: timed == "1" },
        ..Run::default()
    };
    let mut k = 1;
    for i in 0..=(length / step) as usize {
        let d = i as f32 * step;
        while k + 1 < points.len() && points[k][3] < d {
            k += 1;
        }
        let (a, b) = (points[k - 1], points[k]);
        let part = if b[3] > a[3] { ((d - a[3]) / (b[3] - a[3])).clamp(0.0, 1.0) } else { 1.0 };
        let mix = |n: usize| a[n] + (b[n] - a[n]) * part;
        run.t.push(mix(0));
        run.x.push(mix(1));
        run.z.push(mix(2));
    }
    run.distance = (run.t.len() - 1) as f32 * step;
    if !splits.is_empty() {
        for s in numbers(splits, ',')? {
            let i = run.t.partition_point(|t| *t < s);
            run.splits.push((s, i as f32 * step));
        }
    }
    Some(Ghost { run: Arc::new(run), start_z, date: date.into() })
}

/// A run and a ghost of it have the same time, give or take the rounding.
const SAME: f32 = 0.004;

/// Name and class of the car of the ghost with this time, if the game's save has one.
pub fn car_of(dir: &Path, stage: &str, time: f32) -> Option<(String, String)> {
    fs::read_to_string(dir.join(FILE)).ok()?.lines().find_map(|l| {
        let f: Vec<&str> = l.splitn(7, '\t').collect();
        let &[_, length, z, car, class, t, _] = f.as_slice() else { return None };
        let same = (t.parse::<f32>().ok()? - time).abs() < SAME && gamedata::stage_name(length.parse().ok()?, z.parse().ok()?) == stage;
        same.then(|| (car.into(), class.into()))
    })
}

/// A drive as it is in the save.
#[derive(Debug)]
struct Saved {
    vehicle: u32,
    ms: u32,
    /// Milliseconds of each part between two splits.
    parts: Vec<u32>,
    /// x, y, z and how much of the stage is done.
    points: Vec<[f64; 4]>,
}

/// The game notes the car every 4/15 s, the first time half a second into the drive.
const TICK: f64 = 4.0 / 15.0;
const FIRST: f64 = 0.5;

/// After "GHST" and a name come fields: tag, length, value. After those the points: three
/// coordinates and the progress in 65536 parts, with other things now and then in between.
fn read(drive: &[u8]) -> Option<Saved> {
    if !drive.starts_with(b"GHST") {
        return None;
    }
    let u32s = |b: &[u8]| b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect::<Vec<u32>>();
    let (mut parts, mut ms, mut vehicle) = (Vec::new(), None, None);
    let mut o = 0x35;
    loop {
        let (tag, len) = (*drive.get(o)?, *drive.get(o + 1)? as usize);
        if tag == 0x10 {
            break;
        }
        let value = u32s(drive.get(o + 2..o + 2 + len)?);
        match tag {
            3 => parts = value,
            4 => ms = value.first().copied(),
            0x0f => vehicle = value.first().copied(),
            _ => {}
        }
        o += 2 + len;
    }
    let mut points: Vec<[f64; 4]> = Vec::new();
    let mut last: Option<([f64; 3], i32)> = None;
    let mut o = 0xa1;
    while o + 14 < drive.len() {
        let at = |i: usize| f32::from_le_bytes([drive[o + i], drive[o + i + 1], drive[o + i + 2], drive[o + i + 3]]) as f64;
        let (p, part) = ([at(0), at(4), at(8)], u16::from_le_bytes([drive[o + 12], drive[o + 13]]) as i32);
        let fits = p.iter().all(|v| v.is_finite() && (1e-3..20000.0).contains(&v.abs()))
            && match last {
                None => part < 40 && p[1].abs() < 3000.0 && p.iter().all(|v| v.abs() > 0.05),
                Some((q, before)) => (0..3).map(|i| (p[i] - q[i]).powi(2)).sum::<f64>().sqrt() < 45.0 && (-399..1500).contains(&(part - before)),
            };
        if fits {
            last = Some((p, part));
            points.push([p[0], p[1], p[2], part as f64 / 65535.0]);
            o += 14;
        } else {
            o += 1;
        }
    }
    Some(Saved { vehicle: vehicle?, ms: ms?, parts, points }).filter(|s| s.points.len() >= 4)
}

impl Saved {
    fn time_at(&self, i: usize) -> f64 {
        i as f64 * TICK + FIRST
    }

    /// The stage: where the drive starts, and how long it is.
    fn stage(&self) -> Option<(f32, f32)> {
        let long: f64 = self.points.windows(2).map(|w| (0..3).map(|i| (w[1][i] - w[0][i]).powi(2)).sum::<f64>().sqrt()).sum();
        let off = |s: &(f32, f32, String)| (s.1 as f64 - self.points[0][2]).abs() + (s.0 as f64 - long).abs() / 20.0;
        // A rallycross race is several laps, so it does not compare with the stages.
        let near = gamedata::stages().into_iter().filter(|s| off(s) < 40.0).min_by(|a, b| off(a).total_cmp(&off(b)));
        near.filter(|s| !s.2.starts_with("RX,")).map(|s| (s.0, s.1))
    }

    /// Whether the points are evenly spaced in time: the splits, which are at even parts of the
    /// stage, and the finish must come out where the game timed them.
    fn timed(&self) -> bool {
        let n = self.parts.len();
        let mut clock = 0.0;
        for (i, ms) in self.parts.iter().take(n.saturating_sub(1)).enumerate() {
            clock += *ms as f64 / 1000.0;
            let part = (i + 1) as f64 / n as f64;
            let Some(k) = self.points.windows(2).position(|w| w[0][3] <= part && w[1][3] > part) else { return false };
            let (a, b) = (self.points[k][3], self.points[k + 1][3]);
            if (self.time_at(k) + (part - a) / (b - a) * TICK - clock).abs() >= 0.5 {
                return false;
            }
        }
        let rest = self.ms as f64 / 1000.0 - self.time_at(self.points.len() - 1);
        n > 0 && rest > -0.3 && rest < 1.0
    }

    /// `date` gets the stage, its length and start, the car and the time.
    fn line(&self, number: u32, date: impl Fn(&str, &str, f32) -> String) -> Option<String> {
        let (length, z) = self.stage()?;
        let name = gamedata::vehicle(self.vehicle).map(|(name, class)| (name.to_string(), class.to_string()));
        let (car, class) = name.unwrap_or_else(|| (format!("Unknown car {}", self.vehicle), String::new()));
        let (time, timed) = (self.ms as f64 / 1000.0, self.timed());
        let mut splits = Vec::new();
        for ms in self.parts.iter().take(self.parts.len().saturating_sub(1)).filter(|_| timed) {
            splits.push(splits.last().unwrap_or(&0) + ms);
        }
        let splits: Vec<String> = splits.iter().map(|ms| format!("{:.3}", *ms as f64 / 1000.0)).collect();
        let day = date(&gamedata::stage_name(length, z), &car, time as f32);
        let mut out = format!("{number}\t{length:.3}\t{z:.3}\t{car}\t{class}\t{time:.3}\t{day}\t{}\t{}\t", timed as u8, splits.join(","));
        let mut far = f64::MIN;
        for (i, p) in self.points.iter().enumerate() {
            // Only where the car gets further than before.
            if p[3] > far {
                far = p[3];
                let _ = write!(out, "{}{:.3} {:.1} {:.1} {:.1}", if i > 0 { ";" } else { "" }, self.time_at(i), p[0], p[2], p[3] * length as f64);
            }
        }
        Some(out)
    }
}

/// Copies the ghosts out of the game's save again. `drives` are the drives with their numbers,
/// `day` when the save was written. True if there is anything new.
pub fn refresh(dir: &Path, drives: &[(u32, Vec<u8>)], day: &str) -> io::Result<bool> {
    let before = fs::read_to_string(dir.join(FILE)).unwrap_or_default();
    let known: Vec<(String, String, f32, String)> = before
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(8, '\t').collect();
            Some((gamedata::stage_name(f.get(1)?.parse().ok()?, f.get(2)?.parse().ok()?), f.get(3)?.to_string(), f.get(5)?.parse().ok()?, f.get(6)?.to_string()))
        })
        .collect();
    let runs: Vec<(String, recorder::Ends)> = recorder::list(dir).iter().filter_map(|p| Some((recorder::id(p), recorder::ends(p)?))).collect();
    let date = |stage: &str, car: &str, time: f32| {
        // A ghost we know keeps its date. A new one is a drive we recorded, or was made just now.
        if let Some(k) = known.iter().find(|k| k.0 == stage && k.1 == car && (k.2 - time).abs() < 0.0015) {
            return k.3.clone();
        }
        let same = |e: &recorder::Ends| e.finished() && (e.time() - time).abs() < SAME && gamedata::stage_name(e.length(), e.start_z()) == stage;
        let run = runs.iter().rev().find(|(id, e)| id.len() >= 8 && id.is_ascii() && same(e));
        run.map_or_else(|| day.to_string(), |(id, _)| format!("{}-{}-{}", &id[..4], &id[4..6], &id[6..8]))
    };
    let lines: Vec<String> = drives.iter().filter_map(|(n, d)| read(d)?.line(*n, date)).collect();
    let after = lines.join("\n");
    if lines.is_empty() || after == before.trim_end() {
        return Ok(false);
    }
    let part = dir.join("ghosts.tsv.new");
    fs::write(&part, after)?;
    fs::rename(part, dir.join(FILE))?;
    Ok(true)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A straight 2 km drive at 20 m/s along x, starting at z 121.7 like the made-up runs.
    pub fn line(number: u32, time: f32, date: &str, timed: bool) -> String {
        let path: Vec<String> = (0..=100).map(|i| format!("{} {} 121.7 {}", time * i as f32 / 100.0, i * 20, i * 20)).collect();
        format!("{number}\t2000\t121.7\tA car\tR5\t{time}\t{date}\t{}\t{}\t{}", timed as u8, time / 2.0, path.join(";"))
    }

    #[test]
    fn a_ghost_becomes_a_run_without_speeds() {
        let g = parse(&line(7, 100.0, "2026-12-28", true)).unwrap();
        let r = &g.run;
        assert!(g.timed() && r.finished && r.speed.is_empty());
        assert_eq!((r.car.as_str(), r.class.as_str()), ("A car", "R5"));
        assert_eq!((r.id.as_str(), r.t.len(), r.distance), ("ghost-7", 401, 2000.0));
        assert!((r.t[100] - 25.0).abs() < 0.01 && (r.x[100] - 500.0).abs() < 0.1);
        assert_eq!(r.splits, vec![(50.0, 1000.0)]);
        assert!(!parse(&line(7, 100.0, "2026-12-28", false)).unwrap().timed());
        for broken in ["", "1\t2", &line(1, f32::NAN, "", true), &line(1, 100.0, "", true).replace(';', ";x ")] {
            assert!(parse(broken).is_none());
        }
    }

    /// Subida por carretera as a straight line, in the way the save has it.
    fn drive(vehicle: u32, seconds: f64) -> Vec<u8> {
        let mut d = b"GHST".to_vec();
        d.resize(0x35, 0);
        for (tag, value) in [(3u8, vec![(seconds * 250.0) as u32; 4]), (4, vec![(seconds * 1000.0) as u32]), (0x0f, vec![vehicle])] {
            d.extend([tag, value.len() as u8 * 4]);
            value.iter().for_each(|v| d.extend(v.to_le_bytes()));
        }
        d.extend([0x10, 4]);
        d.resize(0xa1, 0);
        let mut t = FIRST;
        while t < seconds {
            let part = (t - FIRST) / (seconds - FIRST);
            [-1614.0, 100.0, -3003.0 + part * 4380.0].iter().for_each(|v| d.extend((*v as f32).to_le_bytes()));
            d.extend(((part * 65535.0) as u16).to_le_bytes());
            t += TICK;
        }
        d.extend([0xff; 40]);
        d
    }

    #[test]
    fn ghosts_are_copied_from_the_save_and_known_ones_keep_their_date() {
        let dir = std::env::temp_dir().join(format!("dirt-triggers-ghosts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(refresh(&dir, &[(23, drive(600, 124.0)), (24, vec![1; 400])], "2026-12-28").unwrap());
        let stage = "ES, Ribadelles, Subida por carretera";
        let g = &load(&dir)[0];
        assert_eq!((g.run.id.as_str(), g.run.car.as_str(), g.run.class.as_str(), g.run.track.as_str()), ("ghost-23", "Ford Fiesta R5 MKII", "R5", stage));
        assert_eq!((g.run.time, g.date.as_str(), g.timed(), g.run.splits.len()), (124.0, "2026-12-28", true, 3));
        assert!((g.run.splits[1].1 - 2190.0).abs() < 15.0, "{:?}", g.run.splits);
        assert_eq!(car_of(&dir, stage, 124.0), Some(("Ford Fiesta R5 MKII".into(), "R5".into())));
        assert_eq!(car_of(&dir, stage, 124.1), None);
        // A day later: the same one under another number, and a faster one.
        assert!(refresh(&dir, &[(3, drive(600, 124.0)), (23, drive(478, 116.0))], "2026-12-29").unwrap());
        let all: Vec<_> = load(&dir).iter().map(|g| (g.run.id.clone(), g.date.clone())).collect();
        assert_eq!(all, [("ghost-3".to_string(), "2026-12-28".to_string()), ("ghost-23".into(), "2026-12-29".into())]);
        assert!(!refresh(&dir, &[(3, drive(600, 124.0)), (23, drive(478, 116.0))], "2026-12-30").unwrap());
        // Nothing readable: keep what there is.
        assert!(!refresh(&dir, &[(3, vec![0; 300])], "2026-12-30").unwrap() && load(&dir).len() == 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}

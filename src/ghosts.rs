//! The game's own ghosts, copied out of its save into `ghosts.tsv` beside the runs. They have
//! the car's path and its times, but no speed, pedals or gears.
//!
//! One line per ghost, fields separated by tabs: number, stage length, z of the start, car, class,
//! stage time, the day the game last saved it (YYYY-MM-DD, or empty if that says nothing about the drive), 1 if the times along the way can be trusted, split times in
//! seconds, and the path as `seconds x z metres` separated by semicolons.
use std::fs;
use std::path::Path;
use std::sync::Arc;

use crate::gamedata;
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
}

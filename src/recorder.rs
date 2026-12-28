//! Saves each stage run to a file of raw game packets, for `dirt-triggers --runs`.
//!
//! A run starts when the stage clock starts and ends when the clock goes back (finish, restart
//! or a new stage). Packets are written as they arrive, so a run survives the program being
//! killed: the half-written `.part` file is picked up the next time the recorder starts.
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::notes;

pub const MAGIC: &[u8; 8] = b"DTRUN001";
pub const PACKET: usize = 264;
/// Shorter runs than this are restarts and false starts, not worth keeping.
const MIN_SECONDS: f32 = 10.0;
const MIN_METRES: f32 = 100.0;

pub fn field(packet: &[u8], i: usize) -> f32 {
    match packet.get(i * 4..i * 4 + 4) {
        Some(b) => {
            let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            if v.is_finite() {
                v
            } else {
                0.0
            }
        }
        None => 0.0,
    }
}

pub const F_RUN_TIME: usize = 0;
pub const F_LAP_TIME: usize = 1;
pub const F_DISTANCE: usize = 2;
pub const F_Z: usize = 6;
pub const F_TRACK_LENGTH: usize = 61;

pub const FINISH_SLACK: f32 = 30.0;

struct Run {
    out: BufWriter<File>,
    part: PathBuf,
    last_lap_time: f32,
    last_saved_at: f32,
    first_lap_time: f32,
    max_distance: f32,
    packets: u32,
    last_flush: Instant,
}

pub struct Recorder {
    dir: PathBuf,
    interval: f32,
    keep: usize,
    run: Option<Run>,
    /// Supplies the file name; replaced in tests.
    pub stamp: fn() -> String,
}

fn local_stamp() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Keeps a finished recording if it is long enough, otherwise deletes it. Returns the kept path.
fn settle(part: &Path, seconds: f32, metres: f32) -> Option<PathBuf> {
    if seconds < MIN_SECONDS || metres < MIN_METRES {
        let _ = fs::remove_file(part);
        return None;
    }
    let done = part.with_extension("");
    fs::rename(part, &done).ok().map(|_| done)
}

impl Recorder {
    pub fn new(dir: PathBuf, rate: u16, keep: u16) -> Recorder {
        let r = Recorder { dir, interval: 1.0 / rate.max(1) as f32, keep: keep.max(1) as usize, run: None, stamp: local_stamp };
        r.recover();
        r
    }

    /// Finishes recordings left behind by a program that was killed.
    fn recover(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "part") {
                let (seconds, metres) = span(&p).unwrap_or((0.0, 0.0));
                settle(&p, seconds, metres);
            }
        }
    }

    /// Feed every packet from the game. Returns a line for the log when a run is saved.
    pub fn packet(&mut self, raw: &[u8]) -> Option<String> {
        if raw.len() < PACKET {
            return None;
        }
        let raw = &raw[..PACKET];
        let lap_time = field(raw, F_LAP_TIME);
        let run_time = field(raw, F_RUN_TIME);
        let mut note = None;
        if self.run.as_ref().is_some_and(|r| lap_time < r.last_lap_time - 0.5) {
            note = self.finish();
        }
        if lap_time <= 0.0 {
            return note;
        }
        if self.run.is_none() {
            self.run = self.begin(lap_time);
        }
        let Some(run) = self.run.as_mut() else { return note };
        run.last_lap_time = lap_time;
        run.max_distance = run.max_distance.max(field(raw, F_DISTANCE));
        let due = run.packets == 0 || run_time < run.last_saved_at || run_time - run.last_saved_at >= self.interval - 0.002;
        if due {
            if run.out.write_all(raw).is_err() {
                self.run = None;
                return note;
            }
            run.last_saved_at = run_time;
            run.packets += 1;
            if run.last_flush.elapsed().as_secs() >= 2 {
                let _ = run.out.flush();
                run.last_flush = Instant::now();
            }
        }
        note
    }

    fn begin(&self, lap_time: f32) -> Option<Run> {
        fs::create_dir_all(&self.dir).ok()?;
        let part = self.dir.join(format!("{}.dtr.part", (self.stamp)()));
        let mut out = BufWriter::new(File::create(&part).ok()?);
        out.write_all(MAGIC).ok()?;
        Some(Run { out, part, last_lap_time: lap_time, last_saved_at: 0.0, first_lap_time: lap_time, max_distance: 0.0, packets: 0, last_flush: Instant::now() })
    }

    /// Writes what is still in memory. Call when the game goes quiet: the run can be looked at
    /// then, and it only ends once the next one starts.
    pub fn flush(&mut self) {
        if let Some(run) = self.run.as_mut() {
            let _ = run.out.flush();
        }
    }

    /// Closes the current run. Call when the program stops.
    pub fn finish(&mut self) -> Option<String> {
        let mut run = self.run.take()?;
        let _ = run.out.flush();
        drop(run.out);
        let seconds = run.last_lap_time - run.first_lap_time;
        let kept = settle(&run.part, seconds, run.max_distance)?;
        self.prune();
        Some(format!(
            "run saved: {} ({}:{:04.1}, {:.1} km)",
            kept.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            (run.last_lap_time / 60.0) as u32,
            run.last_lap_time % 60.0,
            run.max_distance / 1000.0
        ))
    }

    /// Deletes the oldest runs, but never the best one of a stage or one with a note.
    fn prune(&self) {
        let runs = list(&self.dir);
        let Some(extra) = runs.len().checked_sub(self.keep).filter(|n| *n > 0) else { return };
        // Without the notes we cannot tell which runs matter, so delete nothing.
        let Ok(noted) = notes::runs(&self.dir) else { return };
        let ends: Vec<Option<Ends>> = runs.iter().map(|p| ends(p)).collect();
        let best = |e: &Ends| e.finished() && !ends.iter().flatten().any(|o| o.finished() && o.same_stage(e.length(), e.start_z()) && o.time() < e.time());
        let old: Vec<&PathBuf> = runs
            .iter()
            .zip(&ends)
            .filter(|(p, e)| !e.as_ref().is_some_and(best) && !noted.contains(&id(p)))
            .map(|(p, _)| p)
            .take(extra)
            .collect();
        for p in old {
            let _ = fs::remove_file(p);
        }
    }
}

/// The run being recorded, if there is enough of it to look at. Its packets are complete up to
/// the last `flush`.
pub fn current(dir: &Path) -> Option<(PathBuf, Ends)> {
    let parts = fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "part"));
    let path = parts.max()?;
    let e = ends(&path)?;
    (e.time() - field(&e.first, F_LAP_TIME) >= MIN_SECONDS && e.distance() >= MIN_METRES).then_some((path, e))
}

/// Saved runs, oldest first.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut runs: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "dtr")).collect())
        .unwrap_or_default();
    runs.sort();
    runs
}

/// What a run is called: its file name, which is when it started.
pub fn id(path: &Path) -> String {
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    name.split('.').next().unwrap_or_default().to_string()
}

/// The first and last packet of a run. Enough to list it without reading all of it.
#[derive(Clone)]
pub struct Ends {
    pub first: Vec<u8>,
    pub last: Vec<u8>,
}

pub fn ends(path: &Path) -> Option<Ends> {
    let mut f = File::open(path).ok()?;
    let packets = f.metadata().ok()?.len().checked_sub(MAGIC.len() as u64)? / PACKET as u64;
    let mut head = vec![0u8; MAGIC.len() + PACKET];
    f.read_exact(&mut head).ok()?;
    let first = head.strip_prefix(MAGIC.as_slice())?.to_vec();
    let mut last = vec![0u8; PACKET];
    f.seek(SeekFrom::Start(MAGIC.len() as u64 + packets.checked_sub(1)? * PACKET as u64)).ok()?;
    f.read_exact(&mut last).ok()?;
    Some(Ends { first, last })
}

impl Ends {
    pub fn length(&self) -> f32 {
        field(&self.first, F_TRACK_LENGTH)
    }

    pub fn start_z(&self) -> f32 {
        field(&self.first, F_Z)
    }

    pub fn time(&self) -> f32 {
        field(&self.last, F_LAP_TIME)
    }

    pub fn distance(&self) -> f32 {
        field(&self.last, F_DISTANCE)
    }

    /// The finish line is not exactly at the stage length the game reports.
    pub fn finished(&self) -> bool {
        self.length() > 0.0 && self.distance() >= self.length() - FINISH_SLACK
    }

    /// A reversed stage can share the length, but not the start.
    pub fn same_stage(&self, length: f32, start_z: f32) -> bool {
        (self.length() - length).abs() < 0.05 && (self.start_z() - start_z).abs() < 30.0
    }
}

/// The packets of a saved run.
pub fn read(path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    let body = bytes.strip_prefix(MAGIC.as_slice())?;
    Some(body[..body.len() - body.len() % PACKET].to_vec())
}

/// Stage-clock seconds and metres covered by a recording.
fn span(path: &Path) -> Option<(f32, f32)> {
    let body = read(path)?;
    let mut packets = body.chunks_exact(PACKET);
    let first = packets.next()?;
    let (mut last_time, mut metres) = (field(first, F_LAP_TIME), field(first, F_DISTANCE));
    for p in packets {
        last_time = field(p, F_LAP_TIME);
        metres = metres.max(field(p, F_DISTANCE));
    }
    Some((last_time - field(first, F_LAP_TIME), metres))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(run_time: f32, lap_time: f32, distance: f32) -> Vec<u8> {
        let mut f = [0f32; 66];
        f[F_RUN_TIME] = run_time;
        f[F_LAP_TIME] = lap_time;
        f[F_DISTANCE] = distance;
        f.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dirt-triggers-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    /// Drives `seconds` of stage at 80 packets a second and 20 m/s, starting at `from` on the stage clock.
    fn drive(r: &mut Recorder, clock0: f32, from: f32, seconds: f32) -> Vec<String> {
        let mut notes = Vec::new();
        for i in 0..(seconds * 80.0) as u32 {
            let t = from + i as f32 / 80.0;
            notes.extend(r.packet(&packet(clock0 + t, t, t * 20.0)));
        }
        notes
    }

    #[test]
    fn a_run_is_saved_when_the_clock_goes_back() {
        let dir = temp("save");
        let mut r = Recorder::new(dir.clone(), 40, 100);
        r.stamp = || "run-a".into();
        // Countdown: clock at zero, nothing recorded.
        for i in 0..80 {
            assert!(r.packet(&packet(i as f32 / 80.0, 0.0, 0.0)).is_none());
        }
        assert!(list(&dir).is_empty());
        assert!(drive(&mut r, 1.0, 0.0125, 30.0).is_empty());
        // Finish: the clock returns to zero.
        let note = r.packet(&packet(40.0, 0.0, 0.0)).expect("saved");
        assert!(note.contains("run-a.dtr") && note.contains("0.6 km"), "{note}");
        let runs = list(&dir);
        assert_eq!(runs.len(), 1);
        let body = read(&runs[0]).unwrap();
        let n = body.len() / PACKET;
        // 30 s at 40 a second, from 80 a second of packets.
        assert!((1150..=1250).contains(&n), "{n} packets");
        assert!(field(&body[..PACKET], F_LAP_TIME) > 0.0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restarts_and_false_starts_are_dropped() {
        let dir = temp("short");
        let mut r = Recorder::new(dir.clone(), 40, 100);
        r.stamp = || "short".into();
        drive(&mut r, 0.0, 0.0125, 4.0);
        assert!(r.packet(&packet(9.0, 0.0125, 0.0)).is_none());
        r.finish();
        assert!(list(&dir).is_empty());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pause_does_not_split_the_run() {
        let dir = temp("pause");
        let mut r = Recorder::new(dir.clone(), 40, 100);
        r.stamp = || "paused".into();
        drive(&mut r, 0.0, 0.0125, 12.0);
        r.flush();
        let (path, e) = current(&dir).unwrap();
        assert!(id(&path) == "paused" && (e.time() - 12.0).abs() < 0.1, "{} {}", path.display(), e.time());
        // Paused: no packets. Then the stage clock carries on from where it was.
        drive(&mut r, 500.0, 12.0125, 12.0);
        assert!(r.finish().is_some());
        assert_eq!(list(&dir).len(), 1);
        assert!(current(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_killed_recording_is_recovered_and_old_runs_are_pruned() {
        let dir = temp("recover");
        {
            let mut r = Recorder::new(dir.clone(), 40, 100);
            r.stamp = || "killed".into();
            drive(&mut r, 0.0, 0.0125, 20.0);
            if let Some(run) = r.run.as_mut() {
                run.out.flush().unwrap();
            }
            // Dropped without finish(), as when the process is killed.
        }
        assert!(list(&dir).is_empty());
        let mut r = Recorder::new(dir.clone(), 40, 2);
        assert_eq!(list(&dir).len(), 1);
        for name in ["z1", "z2"] {
            r.stamp = if name == "z1" { || "z1".into() } else { || "z2".into() };
            drive(&mut r, 0.0, 0.0125, 15.0);
            r.finish();
        }
        let names: Vec<String> = list(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["z1.dtr", "z2.dtr"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn best_runs_and_runs_with_notes_are_never_pruned() {
        let dir = temp("prune");
        fs::create_dir_all(&dir).unwrap();
        for (i, pace) in [1.0, 0.9, 1.1, 0.8, 0.95].iter().enumerate() {
            fs::write(dir.join(format!("20261226-12000{i}.dtr")), crate::runs::fake_run(*pace, None, 2000.0)).unwrap();
        }
        assert!(notes::save(&dir, "a\tsome stage\t20261226-120000\t\t\t\tfirst try").unwrap());
        Recorder::new(dir.clone(), 40, 3).prune();
        let left: Vec<String> = list(&dir).iter().map(|p| id(p)).collect();
        assert_eq!(left, ["20261226-120000", "20261226-120002", "20261226-120004"]);
        let _ = fs::remove_dir_all(&dir);
    }
}

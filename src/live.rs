//! The live map: a small web page served on localhost while the app runs.
//!
//! The telemetry thread calls `feed` with every packet. Each open page holds one `/events`
//! connection (server-sent events) for the car, and asks `/stage` for the saved runs to race
//! whenever a run starts or is saved.
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::recorder::{self, field, F_DISTANCE, F_LAP_TIME};
use crate::runs::{self, Run};
use crate::{gamedata, log};

const PAGE: &str = include_str!("live.html");
const TICK: Duration = Duration::from_millis(30);
/// The game sends nothing while paused, in menus and after the finish.
const SILENT: Duration = Duration::from_millis(500);
const TRAIL_STEP: f32 = 5.0;

const F_X: usize = 4;
const F_Z: usize = 6;
const F_SPEED: usize = 7;
const F_FORWARD_X: usize = 14;
const F_FORWARD_Z: usize = 16;
const F_GEAR: usize = 33;
const F_SECTOR: usize = 48;
const F_TRACK_LENGTH: usize = 61;
const F_MAX_RPM: usize = 63;
const F_IDLE_RPM: usize = 64;
const F_MAX_GEARS: usize = 65;

struct State {
    packet: Vec<u8>,
    at: Option<Instant>,
    seq: u64,
    /// Goes up when a run starts, and when one is saved: the page then asks for `/stage` again.
    run: u32,
    saved: u32,
    start_z: f32,
    /// (stage clock, metres) at each split passed in this run.
    splits: Vec<(f32, f32)>,
    trail: Vec<(f32, f32)>,
    trail_at: f32,
}

static STATE: Mutex<State> = Mutex::new(State {
    packet: Vec::new(),
    at: None,
    seq: 0,
    run: 0,
    saved: 0,
    start_z: 0.0,
    splits: Vec::new(),
    trail: Vec::new(),
    trail_at: 0.0,
});

impl State {
    fn feed(&mut self, raw: &[u8]) {
        if raw.len() < recorder::PACKET {
            return;
        }
        let raw = &raw[..recorder::PACKET];
        let (lap, distance) = (field(raw, F_LAP_TIME), field(raw, F_DISTANCE));
        let new_run = self.packet.is_empty()
            || lap < field(&self.packet, F_LAP_TIME) - 0.5
            || field(raw, F_TRACK_LENGTH) != field(&self.packet, F_TRACK_LENGTH);
        if new_run {
            self.run += 1;
            self.splits.clear();
            self.trail.clear();
            self.trail_at = f32::MIN;
        }
        // The start line is where the car stands during the countdown.
        if new_run || lap <= 0.0 {
            self.start_z = field(raw, F_Z);
        }
        if !new_run && lap > 0.0 && field(raw, F_SECTOR) > field(&self.packet, F_SECTOR) {
            self.splits.push((lap, distance));
        }
        if distance >= self.trail_at + TRAIL_STEP {
            self.trail_at = distance;
            self.trail.push((field(raw, F_X), field(raw, F_Z)));
        }
        self.packet.clear();
        self.packet.extend_from_slice(raw);
        self.at = Some(Instant::now());
        self.seq += 1;
    }

    fn event(&self) -> String {
        let f = |i| field(&self.packet, i);
        let on = self.at.is_some_and(|t| t.elapsed() < SILENT);
        format!(
            "{{\"on\":{on},\"run\":{},\"saved\":{},\"len\":{:.2},\"lap\":{:.3},\"d\":{:.2},\"x\":{:.2},\"z\":{:.2},\"hx\":{:.4},\"hz\":{:.4},\"v\":{:.0},\"g\":{:.0},\"sp\":{}}}",
            self.run,
            self.saved,
            f(F_TRACK_LENGTH),
            f(F_LAP_TIME),
            f(F_DISTANCE),
            f(F_X),
            f(F_Z),
            f(F_FORWARD_X),
            f(F_FORWARD_Z),
            f(F_SPEED).abs() * 3.6,
            f(F_GEAR),
            pairs(&self.splits, 3)
        )
    }
}

/// Feed every packet from the game, after the recorder has seen it.
pub fn feed(raw: &[u8]) {
    if let Ok(mut s) = STATE.lock() {
        s.feed(raw);
    }
}

/// Tells open pages that there may be a new best run.
pub fn run_saved() {
    if let Ok(mut s) = STATE.lock() {
        s.saved += 1;
    }
}

fn pairs(v: &[(f32, f32)], decimals: usize) -> String {
    let mut out = String::from("[");
    for (i, (a, b)) in v.iter().enumerate() {
        let _ = write!(out, "{}[{a:.decimals$},{b:.1}]", if i > 0 { "," } else { "" });
    }
    out.push(']');
    out
}

fn run_json(r: &Run) -> String {
    let mut out = String::from("{\"id\":");
    runs::text(&mut out, &r.id);
    out.push_str(",\"car\":");
    runs::text(&mut out, &r.car);
    let _ = write!(out, ",\"fin\":{},\"time\":{:.3},\"dist\":{:.0},\"step\":{:.0},\"sp\":{}", r.finished, r.clock_end, r.distance, r.step, pairs(&r.splits, 3));
    runs::numbers(&mut out, "t", &r.t, 3);
    runs::numbers(&mut out, "x", &r.x, 1);
    runs::numbers(&mut out, "z", &r.z, 1);
    out.push('}');
    out
}

/// Saved runs, read once: a stage has many and the page asks at every restart.
#[derive(Default)]
struct Library {
    /// Stage length and start of every recording.
    heads: HashMap<PathBuf, (f32, f32)>,
    runs: HashMap<PathBuf, Option<Arc<Run>>>,
}

fn head(path: &Path) -> Option<(f32, f32)> {
    let mut b = vec![0u8; recorder::MAGIC.len() + recorder::PACKET];
    std::fs::File::open(path).ok()?.read_exact(&mut b).ok()?;
    let p = b.strip_prefix(recorder::MAGIC.as_slice())?;
    Some((field(p, F_TRACK_LENGTH), field(p, F_Z)))
}

impl Library {
    /// Runs on this stage in this direction, oldest first.
    fn on_stage(&mut self, dir: &Path, length: f32, start_z: f32) -> Vec<Arc<Run>> {
        let mut found = Vec::new();
        for path in recorder::list(dir) {
            if !self.heads.contains_key(&path) {
                let Some(h) = head(&path) else { continue };
                self.heads.insert(path.clone(), h);
            }
            let (len, z) = self.heads[&path];
            // A reversed stage can share the length, but not the start.
            if (len - length).abs() < 0.05 && (z - start_z).abs() < 30.0 {
                found.extend(self.runs.entry(path.clone()).or_insert_with(|| runs::load(&path).map(Arc::new)).clone());
            }
        }
        found
    }
}

/// The run to race: the fastest finished one, or the one that got furthest.
fn best(all: &[Arc<Run>]) -> Option<&Arc<Run>> {
    all.iter()
        .filter(|r| r.finished)
        .min_by(|a, b| a.clock_end.total_cmp(&b.clock_end))
        .or_else(|| all.iter().max_by(|a, b| a.distance.total_cmp(&b.distance)))
}

fn stage_json(library: &Mutex<Library>, dir: &Path) -> String {
    let Ok((run, packet, start_z, trail)) = STATE.lock().map(|s| (s.run, s.packet.clone(), s.start_z, s.trail.clone())) else {
        return "{}".into();
    };
    let length = field(&packet, F_TRACK_LENGTH);
    if length <= 0.0 {
        return format!("{{\"run\":{run},\"track\":\"\",\"car\":\"\",\"best\":null,\"last\":null,\"trail\":[]}}");
    }
    let all = library.lock().map(|mut l| l.on_stage(dir, length, start_z)).unwrap_or_default();
    let best = best(&all);
    let last = all.last().filter(|l| best.is_some_and(|b| b.id != l.id));
    let track = gamedata::track(length, start_z).unwrap_or_else(|| format!("Unknown stage ({:.1} km)", length / 1000.0));
    let car = gamedata::car(field(&packet, F_MAX_RPM), field(&packet, F_IDLE_RPM), field(&packet, F_MAX_GEARS)).map(|c| c.name).unwrap_or_default();
    let json = |r: Option<&Arc<Run>>| r.map_or_else(|| "null".into(), |r| run_json(r));
    let mut out = format!("{{\"run\":{run},\"track\":");
    runs::text(&mut out, &track);
    out.push_str(",\"car\":");
    runs::text(&mut out, &car);
    let _ = write!(out, ",\"best\":{},\"last\":{},\"trail\":{}}}", json(best), json(last), pairs(&trail, 1));
    out
}

fn respond(c: &mut TcpStream, status: &str, kind: &str, body: &str) -> io::Result<()> {
    write!(c, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    c.write_all(body.as_bytes())
}

fn events(c: &mut TcpStream) -> io::Result<()> {
    c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nretry: 1000\n\n")?;
    let mut last_seq = u64::MAX;
    let mut last_sent = Instant::now();
    loop {
        let due = last_sent.elapsed() >= SILENT;
        let next = STATE.lock().ok().filter(|s| s.seq != last_seq || due).map(|s| (s.seq, s.event()));
        if let Some((seq, json)) = next {
            // One write per event, so it leaves as one packet.
            c.write_all(format!("data: {json}\n\n").as_bytes())?;
            last_seq = seq;
            last_sent = Instant::now();
        }
        std::thread::sleep(TICK);
    }
}

/// The path asked for, if the request is a GET addressed to this computer by its own name.
/// Checking the name keeps other web sites from reading the page through a DNS trick.
fn wanted(request: &str) -> Option<&str> {
    let mut lines = request.lines();
    let path = lines.next()?.strip_prefix("GET ")?.split(' ').next()?;
    let host = lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("host")).map(|(_, v)| v.trim()))?;
    let name = host.rsplit_once(':').map_or(host, |(n, _)| n);
    ["localhost", "127.0.0.1"].contains(&name).then(|| path.split('?').next().unwrap_or(path))
}

fn serve(mut c: TcpStream, library: &Mutex<Library>, dir: &Path) -> io::Result<()> {
    c.set_nodelay(true)?;
    c.set_read_timeout(Some(Duration::from_secs(5)))?;
    c.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (mut request, mut buf) = (Vec::new(), [0u8; 2048]);
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = c.read(&mut buf)?;
        if n == 0 || request.len() > 16 * 1024 {
            return Ok(());
        }
        request.extend_from_slice(&buf[..n]);
    }
    match wanted(&String::from_utf8_lossy(&request)) {
        Some("/") => respond(&mut c, "200 OK", "text/html; charset=utf-8", PAGE),
        Some("/stage") => respond(&mut c, "200 OK", "application/json", &stage_json(library, dir)),
        Some("/events") => events(&mut c),
        Some(_) => respond(&mut c, "404 Not Found", "text/plain", "not found"),
        None => respond(&mut c, "403 Forbidden", "text/plain", "open this page as localhost"),
    }
}

/// Serves the page for as long as the program runs.
pub fn run(port: u16, dir: PathBuf) {
    let mut complained = false;
    let listener = loop {
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => break l,
            Err(e) => {
                if !complained {
                    log::write(&format!("live map: port {port} is not available: {e}; retrying"));
                    complained = true;
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    };
    log::write(&format!("live map: http://localhost:{port}"));
    accept(listener, dir);
}

fn accept(listener: TcpListener, dir: PathBuf) {
    let library = Arc::new(Mutex::new(Library::default()));
    for c in listener.incoming() {
        let Ok(c) = c else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let (library, dir) = (library.clone(), dir.clone());
        let _ = std::thread::Builder::new().name("live-page".into()).spawn(move || serve(c, &library, &dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(lap: f32, distance: f32, sector: f32) -> Vec<u8> {
        let mut f = [0f32; 66];
        f[F_LAP_TIME] = lap;
        f[F_DISTANCE] = distance;
        f[F_SECTOR] = sector;
        f[F_TRACK_LENGTH] = 2000.0;
        f[F_Z] = 121.7 + distance;
        f.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn state() -> State {
        State { packet: Vec::new(), at: None, seq: 0, run: 0, saved: 0, start_z: 0.0, splits: Vec::new(), trail: Vec::new(), trail_at: 0.0 }
    }

    #[test]
    fn splits_and_trail_belong_to_one_run() {
        let mut s = state();
        for (lap, d, sector) in [(0.0, 0.0, 0.0), (1.0, 10.0, 0.0), (2.0, 20.0, 1.0), (2.1, 21.0, 1.0), (4.0, 40.0, 2.0)] {
            s.feed(&packet(lap, d, sector));
        }
        assert_eq!(s.splits, vec![(2.0, 20.0), (4.0, 40.0)]);
        assert_eq!((s.run, s.trail.len(), s.start_z), (1, 4, 121.7));
        // Restart: the clock goes back.
        s.feed(&packet(0.0, 0.0, 0.0));
        assert_eq!((s.run, s.splits.len(), s.trail.len()), (2, 0, 1));
    }

    #[test]
    fn the_fastest_finished_run_is_the_one_to_race() {
        let run = |id: &str, finished, time, distance| Arc::new(Run { id: id.into(), finished, clock_end: time, distance, ..Run::default() });
        let mut all = vec![run("short", false, 20.0, 400.0), run("long", false, 60.0, 1500.0)];
        assert_eq!(best(&all).unwrap().id, "long");
        all.extend([run("slow", true, 95.0, 2000.0), run("fast", true, 90.0, 2000.0)]);
        assert_eq!(best(&all).unwrap().id, "fast");
        assert!(best(&[]).is_none());
    }

    #[test]
    fn only_requests_addressed_to_this_computer_are_answered() {
        assert_eq!(wanted("GET /stage?x=1 HTTP/1.1\r\nHost: localhost:8777\r\n\r\n"), Some("/stage"));
        assert_eq!(wanted("GET / HTTP/1.1\r\nAccept: */*\r\nhost: 127.0.0.1:8777\r\n\r\n"), Some("/"));
        assert_eq!(wanted("GET / HTTP/1.1\r\nHost: evil.example:8777\r\n\r\n"), None);
        assert_eq!(wanted("POST / HTTP/1.1\r\nHost: localhost:8777\r\n\r\n"), None);
        assert_eq!(wanted("GET / HTTP/1.1\r\n\r\n"), None);
    }

    #[test]
    fn the_server_hands_out_the_page_and_the_runs_of_the_stage() {
        let dir = std::env::temp_dir().join(format!("dirt-triggers-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, pace) in [("20261226-120000", 0.9), ("20261226-120100", 1.0), ("20261226-120200", 0.95)] {
            std::fs::write(dir.join(format!("{name}.dtr")), runs::fake_run(pace, None, 2000.0)).unwrap();
        }
        let all = runs::fake_run(1.0, None, 100.0);
        feed(&all[recorder::MAGIC.len()..][..recorder::PACKET]);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || accept(listener, dir));
        let get = |path: &str| {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(c, "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").unwrap();
            let mut s = String::new();
            c.read_to_string(&mut s).unwrap();
            s
        };
        assert!(get("/").contains("new EventSource"));
        assert!(get("/nothing").starts_with("HTTP/1.1 404"));
        let stage = get("/stage");
        let (b, l) = stage.split_once(",\"last\":").unwrap();
        assert!(b.contains("\"best\":{\"id\":\"20261226-120100\"") && l.starts_with("{\"id\":\"20261226-120200\""));
        assert!(!stage.contains("NaN") && !stage.contains("inf"));

        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(c, "GET /events HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").unwrap();
        let (mut got, mut buf) = (String::new(), [0u8; 1024]);
        while !got.contains("data: {") {
            let n = c.read(&mut buf).unwrap();
            got.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        assert!(got.contains("text/event-stream") && got.contains("\"len\":2000.00"));
    }
}

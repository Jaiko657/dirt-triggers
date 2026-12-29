//! The live map: a small web page served on localhost while the app runs.
//!
//! The telemetry thread calls `feed` with every packet. Each open page holds one `/events`
//! connection (server-sent events) for the car, and asks `/stage` for the saved runs to race
//! whenever a run starts or is saved. The Explore view uses `/stages`, `/run`, `/map` and the
//! notes.
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Read as _, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::recorder::{self, field, Ends, F_DISTANCE, F_LAP_TIME, F_TRACK_LENGTH, F_Z};
use crate::ghosts::{self, Ghost};
use crate::runs::{self, Run, Source};
use crate::swap::{self, Racer};
use crate::whichcar::{self, Car, Drive, Slip};
use crate::{gamedata, log, maps, notes};

const PAGE: &str = include_str!("live.html");
const EXPLORE: &str = include_str!("explore.js");
const TICK: Duration = Duration::from_millis(30);
/// The game sends nothing while paused, in menus and after the finish.
const SILENT: Duration = Duration::from_millis(500);
const TRAIL_STEP: f32 = 5.0;
const LONGEST_REQUEST: usize = 32 * 1024;

const F_X: usize = 4;
const F_SPEED: usize = 7;
const F_FORWARD_X: usize = 14;
const F_FORWARD_Z: usize = 16;
const F_GEAR: usize = 33;
const F_SECTOR: usize = 48;
/// Engine numbers, which name the car or a few it can be.
const F_ENGINE: std::ops::Range<usize> = 63..66;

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
    slip: Slip,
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
    slip: Slip::NONE,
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
            self.slip = Slip::NONE;
        }
        self.slip.feed(raw);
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

/// `rough`: the times along the way are not right, only the path and the stage time.
fn source(r: &Run) -> String {
    format!("\"ghost\":{},\"rough\":{}", r.source != Source::Recorded, r.source == Source::Ghost { timed: false })
}

fn run_json(r: &Run) -> String {
    let mut out = String::from("{\"id\":");
    runs::text(&mut out, &r.id);
    out.push_str(",\"car\":");
    runs::text(&mut out, &r.car);
    out.push_str(",\"cls\":");
    runs::text(&mut out, &r.class);
    let _ = write!(out, ",{},\"fin\":{},\"time\":{:.3},\"dist\":{:.0},\"step\":{:.0},\"sp\":{}", source(r), r.finished, r.clock_end, r.distance, r.step, pairs(&r.splits, 3));
    runs::numbers(&mut out, "t", &r.t, 3);
    runs::numbers(&mut out, "x", &r.x, 1);
    runs::numbers(&mut out, "z", &r.z, 1);
    runs::numbers(&mut out, "v", &r.speed, 0);
    runs::numbers(&mut out, "g", &r.gear, 0);
    out.push('}');
    out
}

/// Saved runs, read once: a stage has many and the page asks at every restart.
#[derive(Default)]
struct Library {
    ends: HashMap<PathBuf, Ends>,
    runs: HashMap<PathBuf, Option<Arc<Run>>>,
    ghosts: Option<Arc<Vec<Ghost>>>,
    /// When the game had written the save the ghosts are from.
    written: Option<u64>,
    cars: HashMap<PathBuf, Car>,
}

impl Library {
    /// Every recording, oldest first.
    fn all(&mut self, dir: &Path) -> Vec<(PathBuf, Ends)> {
        let mut found = Vec::new();
        for path in recorder::list(dir) {
            if !self.ends.contains_key(&path) {
                let Some(e) = recorder::ends(&path) else { continue };
                self.ends.insert(path.clone(), e);
            }
            found.push((path.clone(), self.ends[&path].clone()));
        }
        found
    }

    fn load(&mut self, path: &Path) -> Option<Arc<Run>> {
        self.runs.entry(path.into()).or_insert_with(|| runs::load(path).map(Arc::new)).clone()
    }

    /// A ghost or an answer of the player may name the car of any run.
    fn forget_cars(&mut self) {
        self.cars.clear();
        self.runs.clear();
    }

    /// Reads the game's ghosts again if the game has written them since. While it is writing, or
    /// when they cannot be read, the ones from before stay.
    fn refresh(&mut self, dir: &Path, racer: Option<&Racer>) {
        let Some((racer, written)) = racer.and_then(|r| Some((r, r.written()?))) else { return };
        if self.written == Some(written) {
            return;
        }
        let Ok(drives) = racer.drives() else { return };
        self.written = Some(written);
        match ghosts::refresh(dir, &drives, &swap::day(written)) {
            Ok(false) => {}
            Ok(true) => {
                self.ghosts = None;
                self.forget_cars();
            }
            Err(e) => log::write(&format!("live map: cannot write the ghosts: {e}")),
        }
    }

    /// The car of a recording. Only if its ends leave more than one is all of it read.
    fn car(&mut self, dir: &Path, path: &Path, e: &Ends) -> Car {
        if let Some(c) = self.cars.get(path) {
            return c.clone();
        }
        let (id, stage) = (recorder::id(path), gamedata::stage_name(e.length(), e.start_z()));
        let mut car = whichcar::name(dir, &Drive { id: &id, packet: &e.first, slip: Slip::NONE, stage: &stage, time: e.finished().then(|| e.time()) });
        if !car.maybe.is_empty() {
            // One still being driven changes.
            let done = path.extension().is_some_and(|x| x == "dtr");
            if let Some(r) = if done { self.load(path) } else { runs::load(path).map(Arc::new) } {
                car = Car { name: r.car.clone(), class: r.class.clone(), maybe: r.maybe.clone() };
            }
            if !done {
                return car;
            }
        }
        self.cars.insert(path.into(), car.clone());
        car
    }

    /// The car being driven. At the start the wheels have not told yet: then it is likely the one
    /// with these numbers that was driven last.
    fn car_now(&mut self, dir: &Path, packet: &[u8], slip: Slip, stage: &str) -> Car {
        let car = whichcar::name(dir, &Drive { id: "now", packet, slip, stage, time: None });
        if car.maybe.is_empty() || car.name != car.maybe.join(" or ") {
            return car;
        }
        let same = |e: &Ends| F_ENGINE.into_iter().all(|i| field(&e.first, i) == field(packet, i));
        let last = self.all(dir).into_iter().rev().filter(|(_, e)| same(e)).map(|(p, e)| self.car(dir, &p, &e)).find(|c| car.maybe.contains(&c.name));
        last.unwrap_or(car)
    }

    fn ghosts(&mut self, dir: &Path) -> Arc<Vec<Ghost>> {
        self.ghosts.get_or_insert_with(|| Arc::new(ghosts::load(dir))).clone()
    }

    /// Runs on this stage in this direction, oldest first.
    fn on_stage(&mut self, dir: &Path, length: f32, start_z: f32) -> Vec<Arc<Run>> {
        let paths: Vec<PathBuf> = self.all(dir).into_iter().filter(|(_, e)| e.same_stage(length, start_z)).map(|(p, _)| p).collect();
        paths.iter().filter_map(|p| self.load(p)).collect()
    }
}

/// `"map":` for a stage: which map file, and which road in it.
fn map_json(length: f32, start_z: f32) -> String {
    maps::find(length, start_z).map_or_else(|| "\"map\":null".into(), |m| format!("\"map\":{{\"place\":\"{}\",\"route\":{}}}", m.place, m.route))
}

/// `"race":` for the ghost to race in the game: the one chosen for the next start, the one at the
/// last start and how that went, and whether it is in the game now. Null if that is not set up.
fn race_json(racer: Option<&Racer>) -> String {
    let Some(r) = racer else { return "\"race\":null".into() };
    let mut out = format!("\"race\":{{\"now\":{},\"next\":", r.racing());
    runs::text(&mut out, &r.next().unwrap_or_default());
    let (id, message) = r.last().unwrap_or_default();
    out.push_str(",\"last\":");
    runs::text(&mut out, &id);
    out.push_str(",\"message\":");
    runs::text(&mut out, &message);
    out.push('}');
    out
}

/// Every stage that can be explored, and a line about every run.
fn stages_json(library: &Mutex<Library>, dir: &Path, racer: Option<&Racer>) -> String {
    let can = racer.map(Racer::choices).unwrap_or_default();
    let Ok(mut library) = library.lock() else { return "{}".into() };
    library.refresh(dir, racer);
    let (mut all, ghosts) = (library.all(dir), library.ghosts(dir));
    // The run just driven is only saved when the next one starts, but it is the one to look at.
    all.extend(recorder::current(dir));
    let cars: Vec<Car> = all.iter().map(|(p, e)| library.car(dir, p, e)).collect();
    drop(library);
    let mut stages = gamedata::stages();
    for (_, e) in &all {
        let name = gamedata::stage_name(e.length(), e.start_z());
        if !stages.iter().any(|s| s.2 == name) {
            stages.push((e.length(), e.start_z(), name));
        }
    }
    let mut out = format!("{{{},\"stages\":[", race_json(racer));
    for (i, (length, z, name)) in stages.iter().enumerate() {
        out.push_str(if i > 0 { ",{\"name\":" } else { "{\"name\":" });
        runs::text(&mut out, name);
        let _ = write!(out, ",\"len\":{length:.2},{}}}", map_json(*length, *z));
    }
    out.push_str("],\"runs\":[");
    for g in ghosts.iter() {
        out.push_str("{\"id\":");
        runs::text(&mut out, &g.run.id);
        out.push_str(",\"stage\":");
        runs::text(&mut out, &g.run.track);
        out.push_str(",\"car\":");
        runs::text(&mut out, &g.run.car);
        out.push_str(",\"cls\":");
        runs::text(&mut out, &g.run.class);
        out.push_str(",\"date\":");
        runs::text(&mut out, &g.date);
        // The time tells whether the save still has this ghost under this number.
        let can = can.get(&g.run.id).is_some_and(|t| (t - g.run.clock_end).abs() < 0.002);
        let _ = write!(out, ",{},\"can\":{can},\"fin\":true,\"time\":{:.3},\"dist\":{:.0}}},", source(&g.run), g.run.clock_end, g.run.distance);
    }
    for ((path, e), car) in all.iter().zip(&cars) {
        out.push_str("{\"id\":");
        runs::text(&mut out, &recorder::id(path));
        out.push_str(",\"stage\":");
        runs::text(&mut out, &gamedata::stage_name(e.length(), e.start_z()));
        out.push_str(",\"car\":");
        runs::text(&mut out, &car.name);
        out.push_str(",\"cls\":");
        runs::text(&mut out, &car.class);
        out.push_str(",\"maybe\":[");
        for (i, m) in car.maybe.iter().enumerate() {
            out.push_str(if i > 0 { "," } else { "" });
            runs::text(&mut out, m);
        }
        out.push(']');
        let _ = write!(out, ",\"fin\":{},\"time\":{:.3},\"dist\":{:.0}}}", e.finished(), e.time(), e.distance());
        out.push(',');
    }
    if out.ends_with(',') {
        out.pop();
    }
    out.push_str("]}");
    out
}

/// The run to race: the fastest finished one, or the one that got furthest.
fn best(all: &[Arc<Run>]) -> Option<&Arc<Run>> {
    all.iter()
        .filter(|r| r.finished)
        .min_by(|a, b| a.clock_end.total_cmp(&b.clock_end))
        .or_else(|| all.iter().max_by(|a, b| a.distance.total_cmp(&b.distance)))
}

/// The in-game ghost to race: of the class being driven if there is one, and the fastest.
fn ghost_to_race<'a>(ghosts: &[&'a Ghost], class: &str) -> Option<&'a Ghost> {
    ghosts.iter().copied().filter(|g| g.timed()).max_by(|a, b| whichcar::same_class(&a.run.class, class).cmp(&whichcar::same_class(&b.run.class, class)).then_with(|| b.run.time.total_cmp(&a.run.time)))
}

fn stage_json(library: &Mutex<Library>, dir: &Path, racer: Option<&Racer>) -> String {
    let Ok((run, packet, start_z, trail, slip)) = STATE.lock().map(|s| (s.run, s.packet.clone(), s.start_z, s.trail.clone(), s.slip)) else {
        return "{}".into();
    };
    let length = field(&packet, F_TRACK_LENGTH);
    if length <= 0.0 {
        return format!("{{\"run\":{run},\"track\":\"\",\"car\":\"\",\"best\":null,\"last\":null,\"shape\":null,\"map\":null,\"trail\":[]}}");
    }
    let name = gamedata::stage_name(length, start_z);
    let Ok(mut library) = library.lock() else { return "{}".into() };
    library.refresh(dir, racer);
    let (all, ghosts) = (library.on_stage(dir, length, start_z), library.ghosts(dir));
    let Car { name: car, class, .. } = library.car_now(dir, &packet, slip, &name);
    drop(library);
    let ghosts: Vec<&Ghost> = ghosts.iter().filter(|g| (g.run.length - length).abs() < 0.05 && g.run.track == name).collect();
    let mut rivals = all.clone();
    rivals.extend(ghost_to_race(&ghosts, &class).map(|g| g.run.clone()));
    // Another class of car is only a rival when there is nothing in this one.
    let same = |r: &Arc<Run>| whichcar::same_class(&r.class, &class);
    if rivals.iter().any(same) {
        rivals.retain(same);
    }
    let best = best(&rivals);
    let last = all.last().filter(|l| best.is_some_and(|b| b.id != l.id));
    // Without a finished run to draw the road from, the path of any ghost will do.
    let shape = ghosts.first().map(|g| &g.run).filter(|_| best.is_none_or(|b| !b.finished));
    let json = |r: Option<&Arc<Run>>| r.map_or_else(|| "null".into(), |r| run_json(r));
    let mut out = format!("{{\"run\":{run},\"track\":");
    runs::text(&mut out, &name);
    out.push_str(",\"car\":");
    runs::text(&mut out, &car);
    out.push_str(",\"cls\":");
    runs::text(&mut out, &class);
    let _ = write!(out, ",\"best\":{},\"last\":{},\"shape\":{},{},\"trail\":{}}}", json(best), json(last), json(shape), map_json(length, start_z), pairs(&trail, 1));
    out
}

fn respond(c: &mut TcpStream, status: &str, kind: &str, body: &str) -> io::Result<()> {
    write!(c, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    c.write_all(body.as_bytes())
}

/// `answer` is a run and one of the cars it can be, with a tab between.
fn pick_car(library: &mut Library, dir: &Path, answer: &str) -> io::Result<bool> {
    let Some((id, car)) = answer.split_once('\t') else { return Ok(false) };
    let run = library.all(dir).into_iter().chain(recorder::current(dir)).find(|(p, _)| recorder::id(p) == id);
    let Some((path, e)) = run else { return Ok(false) };
    if !library.car(dir, &path, &e).maybe.iter().any(|m| m == car) {
        return Ok(false);
    }
    whichcar::pick(dir, id, car)?;
    library.forget_cars();
    Ok(true)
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

#[derive(Debug, PartialEq)]
struct Request<'a> {
    post: bool,
    path: &'a str,
    /// What follows the question mark, as sent.
    query: &'a str,
    /// Bytes that follow the headers.
    length: usize,
}

/// Reads a request, if it is addressed to this computer by its own name. Checking the name keeps
/// other web sites from reading the page through a DNS trick, and checking where a POST comes
/// from keeps them from writing notes or choosing ghosts.
fn wanted(headers: &str) -> Option<Request<'_>> {
    let mut lines = headers.lines();
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?, first.next()?);
    let fields: Vec<(&str, &str)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k, v.trim())).collect();
    let header = |name: &str| fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| *v);
    let host = header("host")?;
    let name = host.rsplit_once(':').map_or(host, |(n, _)| n);
    let post = method == "POST";
    let ours = ["localhost", "127.0.0.1"].contains(&name) && (method == "GET" || post && header("origin")?.strip_prefix("http://") == Some(host));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    ours.then(|| Request { post, path, query, length: header("content-length").and_then(|l| l.parse().ok()).unwrap_or(0) })
}

fn serve(mut c: TcpStream, library: &Mutex<Library>, dirs: &Dirs) -> io::Result<()> {
    c.set_nodelay(true)?;
    c.set_read_timeout(Some(Duration::from_secs(5)))?;
    c.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (mut got, mut buf) = (Vec::new(), [0u8; 2048]);
    let body = loop {
        if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let n = c.read(&mut buf)?;
        if n == 0 || got.len() > LONGEST_REQUEST {
            return Ok(());
        }
        got.extend_from_slice(&buf[..n]);
    };
    let headers = String::from_utf8_lossy(&got[..body]).into_owned();
    let Some(request) = wanted(&headers) else {
        return respond(&mut c, "403 Forbidden", "text/plain", "open this page as localhost");
    };
    let json = "application/json";
    let missing = |c: &mut TcpStream| respond(c, "404 Not Found", "text/plain", "not found");
    if request.post {
        if !["/note", "/race", "/car"].contains(&request.path) {
            return missing(&mut c);
        }
        if request.length > LONGEST_REQUEST {
            return respond(&mut c, "413 Content Too Large", "text/plain", "too long");
        }
        while got.len() < body + request.length {
            let n = c.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            got.extend_from_slice(&buf[..n]);
        }
        let note = String::from_utf8_lossy(&got[body..body + request.length]).into_owned();
        if request.path == "/race" {
            return match Racer::new(&dirs.home).ok_or_else(|| io::Error::other("not set up")).and_then(|r| r.choose(note.trim())) {
                Ok(true) => respond(&mut c, "200 OK", "text/plain", "saved"),
                Ok(false) => respond(&mut c, "400 Bad Request", "text/plain", "this ghost cannot be raced"),
                Err(e) => {
                    log::write(&format!("live map: cannot choose a ghost: {e}"));
                    respond(&mut c, "500 Internal Server Error", "text/plain", "cannot save")
                }
            };
        }
        if request.path == "/car" {
            let saved = library.lock().map_err(|_| io::Error::other("poisoned")).and_then(|mut l| pick_car(&mut l, &dirs.runs, note.trim()));
            return match saved {
                Ok(true) => respond(&mut c, "200 OK", "text/plain", "saved"),
                Ok(false) => respond(&mut c, "400 Bad Request", "text/plain", "not a car of this run"),
                Err(e) => {
                    log::write(&format!("live map: cannot save a car: {e}"));
                    respond(&mut c, "500 Internal Server Error", "text/plain", "cannot save")
                }
            };
        }
        // One at a time: saving reads and rewrites the file.
        let saved = library.lock().map_err(|_| io::Error::other("poisoned")).and_then(|_one| notes::save(&dirs.runs, &note));
        return match saved {
            Ok(true) => respond(&mut c, "200 OK", "text/plain", "saved"),
            Ok(false) => respond(&mut c, "400 Bad Request", "text/plain", "not a note"),
            Err(e) => {
                log::write(&format!("live map: cannot save a note: {e}"));
                respond(&mut c, "500 Internal Server Error", "text/plain", "cannot save")
            }
        };
    }
    match request.path {
        "/" => respond(&mut c, "200 OK", "text/html; charset=utf-8", PAGE),
        "/explore.js" => respond(&mut c, "200 OK", "text/javascript; charset=utf-8", EXPLORE),
        "/stage" => respond(&mut c, "200 OK", json, &stage_json(library, &dirs.runs, Racer::new(&dirs.home).as_ref())),
        "/stages" => respond(&mut c, "200 OK", json, &stages_json(library, &dirs.runs, Racer::new(&dirs.home).as_ref())),
        "/notes" => match notes::json(&dirs.runs) {
            Ok(n) => respond(&mut c, "200 OK", json, &n),
            Err(_) => respond(&mut c, "500 Internal Server Error", "text/plain", "cannot read the notes"),
        },
        // Runs and maps are looked up in our own lists, so the query never becomes a path.
        "/run" => {
            let path = recorder::list(&dirs.runs).into_iter().find(|p| recorder::id(p) == request.query);
            let current = || recorder::current(&dirs.runs).filter(|(p, _)| recorder::id(p) == request.query).and_then(|(p, _)| runs::load(&p)).map(Arc::new);
            let ghost = || library.lock().ok()?.ghosts(&dirs.runs).iter().find(|g| g.run.id == request.query).map(|g| g.run.clone());
            match path.and_then(|p| library.lock().ok()?.load(&p)).or_else(ghost).or_else(current) {
                Some(r) => respond(&mut c, "200 OK", json, &run_json(&r)),
                None => missing(&mut c),
            }
        }
        "/map" => match maps::all().iter().find(|m| m.place == request.query).and_then(|m| std::fs::read_to_string(dirs.maps.join(format!("{}.json", m.place))).ok()) {
            Some(m) => respond(&mut c, "200 OK", json, &m),
            None => missing(&mut c),
        },
        "/events" => events(&mut c),
        _ => missing(&mut c),
    }
}

/// Where the runs and the maps are, and the program itself.
#[derive(Clone)]
pub struct Dirs {
    pub runs: PathBuf,
    pub maps: PathBuf,
    pub home: PathBuf,
}

/// Serves the page for as long as the program runs.
pub fn run(port: u16, dirs: Dirs) {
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
    accept(listener, dirs);
}

fn accept(listener: TcpListener, dirs: Dirs) {
    let library = Arc::new(Mutex::new(Library::default()));
    for c in listener.incoming() {
        let Ok(c) = c else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let (library, dirs) = (library.clone(), dirs.clone());
        let _ = std::thread::Builder::new().name("live-page".into()).spawn(move || serve(c, &library, &dirs));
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
        State { packet: Vec::new(), at: None, seq: 0, run: 0, saved: 0, start_z: 0.0, splits: Vec::new(), trail: Vec::new(), trail_at: 0.0, slip: Slip::NONE }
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
        let get = |path, query| Some(Request { post: false, path, query, length: 0 });
        assert_eq!(wanted("GET /stage?x=1 HTTP/1.1\r\nHost: localhost:8777\r\n\r\n"), get("/stage", "x=1"));
        assert_eq!(wanted("GET / HTTP/1.1\r\nAccept: */*\r\nhost: 127.0.0.1:8777\r\n\r\n"), get("/", ""));
        assert_eq!(wanted("GET / HTTP/1.1\r\nHost: evil.example:8777\r\n\r\n"), None);
        assert_eq!(wanted("POST / HTTP/1.1\r\nHost: localhost:8777\r\n\r\n"), None);
        assert_eq!(wanted("GET / HTTP/1.1\r\n\r\n"), None);
        // Another site can send a POST here, but its own address comes with it.
        let post = |origin: &str| format!("POST /note HTTP/1.1\r\nHost: localhost:8777\r\nOrigin: {origin}\r\nContent-Length: 7\r\n\r\n");
        assert_eq!(wanted(&post("http://localhost:8777")), Some(Request { post: true, path: "/note", query: "", length: 7 }));
        assert_eq!(wanted(&post("http://evil.example")), None);
        assert_eq!(wanted(&post("http://localhost:3000")), None);
    }

    #[test]
    fn the_server_hands_out_the_page_and_the_runs_of_the_stage() {
        let dir = std::env::temp_dir().join(format!("dirt-triggers-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, pace) in [("20261226-120000", 0.9), ("20261226-120100", 1.0), ("20261226-120200", 0.95)] {
            std::fs::write(dir.join(format!("{name}.dtr")), runs::fake_run(pace, None, 2000.0)).unwrap();
        }
        // The fastest ghost of the class being driven is raced, if its times along the way are good.
        let driven = |line: String| line.replace("\tR5\t", "\tH2 RWD\t");
        let ghost = [
            driven(ghosts::tests::line(1, 20.0, "2026-01-01", true)),
            driven(ghosts::tests::line(2, 10.0, "", true)),
            driven(ghosts::tests::line(3, 8.0, "2026-02-01", false)),
            ghosts::tests::line(4, 5.0, "2026-02-01", true),
        ];
        let all = runs::fake_run(1.0, None, 100.0);
        feed(&all[recorder::MAGIC.len()..][..recorder::PACKET]);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let ghost_file = dir.join(ghosts::FILE);
        let dirs = Dirs { maps: dir.join("maps"), home: dir.clone(), runs: dir };
        let again = dirs.clone();
        std::thread::spawn(move || accept(listener, dirs));
        let talk = |port: u16, request: &str, rest: &str| {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(c, "{request} HTTP/1.1\r\nHost: localhost:{port}\r\n{rest}").unwrap();
            let mut s = String::new();
            c.read_to_string(&mut s).unwrap();
            s
        };
        let ask = |request: &str, rest: &str| talk(port, request, rest);
        let get = |path: &str| ask(&format!("GET {path}"), "\r\n");
        assert!(get("/").contains("new EventSource"));
        assert!(get("/nothing").starts_with("HTTP/1.1 404"));
        let stage = get("/stage");
        let (b, l) = stage.split_once(",\"last\":").unwrap();
        assert!(b.contains("\"best\":{\"id\":\"20261226-120100\"") && l.starts_with("{\"id\":\"20261226-120200\""));
        assert!(!stage.contains("NaN") && !stage.contains("inf"));

        std::fs::write(ghost_file, ghost.join("\n")).unwrap();
        let (listener, dirs) = (TcpListener::bind("127.0.0.1:0").unwrap(), again);
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || accept(listener, dirs));
        let ask = |request: &str, rest: &str| talk(port, request, rest);
        let get = |path: &str| ask(&format!("GET {path}"), "\r\n");
        assert!(get("/stage").contains("\"best\":{\"id\":\"ghost-2\""));
        assert!(get("/run?ghost-3").contains("\"ghost\":true,\"rough\":true"));

        let list = get("/stages");
        assert!(list.contains("\"car\":\"A car\",\"cls\":\"R5\",\"date\":\"2026-02-01\""));
        assert!(list.contains("{\"id\":\"ghost-1\",\"stage\":\"Unknown stage (2.0 km)\"") && list.ends_with("}]}"));
        assert!(list.contains("Ocean Beach") && list.contains("{\"id\":\"20261226-120000\",\"stage\":\"Unknown stage (2.0 km)\""));
        assert!(get("/run?20261226-120000").contains("\"v\":["));
        assert!(get("/run?../20261226-120000").starts_with("HTTP/1.1 404") && get("/map?..").starts_with("HTTP/1.1 404"));
        let note = "a1\tsomewhere\t\t5\t1\t2\tslow";
        let saved = ask("POST /note", &format!("Origin: http://localhost:{port}\r\nContent-Length: {}\r\n\r\n{note}", note.len()));
        assert!(saved.starts_with("HTTP/1.1 200") && get("/notes").contains("\"text\":\"slow\""));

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

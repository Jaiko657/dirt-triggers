//! Stage maps made from the installed game's own files, so a stage has its full map before it
//! has ever been driven: the road, its width, the splits, woods and hills.
//!
//! Each location archive becomes one JSON file in the `maps` folder, for the page to draw.
//! `index.tsv` says which file has which stage. The game's files are only read.
//!
//! Stages the game's files give no map for can have a drawn one: `drawn.tsv` lists them like
//! `index.tsv`, and their files are marked `"drawn":true`. Those have the shape of the road and
//! nothing else, and the page lines them up with the car.
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::gamedata;
use crate::nefs::{Archive, Node, Xml};
use crate::runs::numbers;

/// First line of the index. Change it when the files change, and maps are made again.
const EDITION: &str = "dirt-triggers maps 1";
const DONE: &str = "done";
/// Trees further than this from every road are backdrop.
const NEAR: f32 = 400.0;
/// Hills to keep around the roads.
const MARGIN: f32 = 2000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub length: f32,
    pub start_z: f32,
    /// File name in the maps folder, without `.json`.
    pub place: String,
    pub route: usize,
}

static INDEX: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static DRAWN: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// The map of the stage with this length and start, a drawn one if there is no other.
pub fn find(length: f32, start_z: f32) -> Option<Entry> {
    [&INDEX, &DRAWN].into_iter().find_map(|i| closest(&i.lock().ok()?, length, start_z))
}

fn closest(index: &[Entry], length: f32, start_z: f32) -> Option<Entry> {
    index
        .iter()
        .filter(|e| (e.length - length).abs() < 0.05 && (e.start_z - start_z).abs() < 60.0)
        .min_by(|a, b| (a.start_z - start_z).abs().total_cmp(&(b.start_z - start_z).abs()))
        .cloned()
}

pub fn all() -> Vec<Entry> {
    [&INDEX, &DRAWN].into_iter().flat_map(|i| i.lock().map(|i| i.clone()).unwrap_or_default()).collect()
}

fn entries<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Entry> {
    lines
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some(Entry { length: f.next()?.parse().ok()?, start_z: f.next()?.parse().ok()?, place: f.next()?.into(), route: f.next()?.parse().ok()? })
        })
        .collect()
}

/// Loads the lists of maps. True if every map has been made from the game's files.
pub fn load(dir: &Path) -> bool {
    if let Ok(mut d) = DRAWN.lock() {
        *d = entries(fs::read_to_string(dir.join("drawn.tsv")).unwrap_or_default().lines());
    }
    let text = fs::read_to_string(dir.join("index.tsv")).unwrap_or_default();
    let mut lines = text.lines();
    if lines.next() != Some(EDITION) || lines.next_back() != Some(DONE) {
        return false;
    }
    if let Ok(mut i) = INDEX.lock() {
        *i = entries(lines);
    }
    true
}

struct Route {
    folder: String,
    length: f32,
    /// Metres from the start line, x and z along the middle of the road.
    line: Vec<[f32; 3]>,
    /// Left and right edge of the road: x, z, x, z.
    edges: Vec<[f32; 4]>,
    splits: Vec<f32>,
    start: [f32; 2],
}

fn route(a: &mut Archive, folder: &str) -> io::Result<Route> {
    let missing = || io::Error::new(io::ErrorKind::InvalidData, format!("{folder}: no route in it"));
    let progress = Xml::parse(&a.read(folder, "progress_track.xml")?)?;
    let gates: Vec<Node> = progress.root().child("gates").ok_or_else(missing)?.all("gate").collect();
    let distance = |i: usize| gates.get(i)?.number("distance");
    let (mut start, mut finish, mut splits) = (None, None, Vec::new());
    for s in progress.root().child("routes").and_then(|r| r.child("route")).ok_or_else(missing)?.all("split") {
        let Some(gate) = s.number("gate").map(|g| g as usize) else { continue };
        match s.attr("type") {
            Some("start") => start = Some(gate),
            Some("finish") => finish = Some(gate),
            Some("time") => splits.extend(distance(gate)),
            _ => {}
        }
    }
    let start = start.ok_or_else(missing)?;
    let from = distance(start).ok_or_else(missing)?;
    let length = finish.and_then(distance).ok_or_else(missing)? - from;
    let line: Vec<[f32; 3]> = gates.iter().filter_map(|g| Some((g.number("distance")? - from, g.place("crossing")?))).map(|(d, p)| [d, p[0], p[1]]).collect();
    let at_start = gates.get(start).and_then(|g| g.place("crossing")).ok_or_else(missing)?;

    // The road itself is narrower than the gates. Its limits are measured along `normal`, to the right.
    let mut edges = Vec::new();
    if let Ok(ai) = a.read(folder, "ai_track.xml").and_then(|b| Xml::parse(&b)) {
        for g in ai.root().child("track").and_then(|t| t.child("gates")).iter().flat_map(|g| g.all("gate")) {
            let limit = |kind| g.child("waypoints")?.all("waypoint").find(|w| w.attr("type") == Some(kind))?.number("length");
            if let (Some(p), Some(n), Some(l), Some(r)) = (g.place("position"), g.place("normal"), limit("left_track_limit"), limit("right_track_limit")) {
                edges.push([p[0] + n[0] * l, p[1] + n[1] * l, p[0] + n[0] * r, p[1] + n[1] * r]);
            }
        }
    }
    splits.iter_mut().for_each(|d| *d -= from);
    Ok(Route { folder: folder.into(), length, line, edges, splits, start: at_start })
}

/// Tree positions near the roads. Records of 96 bytes: an id, a 3 by 4 matrix with the position last.
fn trees(b: &[u8], routes: &[Route]) -> Vec<[f32; 2]> {
    let cell = |x: f32, z: f32| ((x / NEAR).floor() as i32, (z / NEAR).floor() as i32);
    let near: HashSet<(i32, i32)> = routes.iter().flat_map(|r| &r.line).flat_map(|p| { let (x, z) = cell(p[1], p[2]); (-1..=1).flat_map(move |i| (-1..=1).map(move |j| (x + i, z + j))) }).collect();
    let f = |r: &[u8], at: usize| f32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]]);
    b.get(72..)
        .unwrap_or_default()
        .chunks_exact(96)
        .map(|r| [f(r, 44), f(r, 48), f(r, 52)])
        // Distant scenery is placed at height zero.
        .filter(|p| p.iter().all(|v| v.is_finite()) && p[1] != 0.0 && near.contains(&cell(p[0], p[2])))
        .map(|p| [p[0], p[2]])
        .collect()
}

/// Hills around the roads: metres between points, x of the first column, z of the first row
/// (rows go towards smaller z), columns, and heights in metres.
fn hills(b: &[u8], routes: &[Route]) -> Option<(f32, f32, f32, usize, Vec<f32>)> {
    let u = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize);
    let (w, h, across) = (u(28)?, u(32)?, u(36)?);
    let data = b.get(56..56 + w.checked_mul(h)?.checked_mul(2)?)?;
    if w < 2 || h < 2 {
        return None;
    }
    // The grid is centred on the game's origin.
    let step = across as f32 / (w - 1) as f32;
    let (cx, cz) = ((w - 1) as f32 / 2.0, (h - 1) as f32 / 2.0);
    let mut span = [f32::MAX, f32::MIN, f32::MAX, f32::MIN];
    for p in routes.iter().flat_map(|r| &r.line) {
        span = [span[0].min(p[1]), span[1].max(p[1]), span[2].min(p[2]), span[3].max(p[2])];
    }
    let clip = |v: f32, n: usize| v.clamp(0.0, (n - 1) as f32) as usize;
    let (c0, c1) = (clip((span[0] - MARGIN) / step + cx, w), clip((span[1] + MARGIN) / step + cx, w));
    let (r0, r1) = (clip(cz - (span[3] + MARGIN) / step, h), clip(cz - (span[2] - MARGIN) / step, h));
    if c1 <= c0 || r1 <= r0 {
        return None;
    }
    let mut out = Vec::with_capacity((c1 - c0 + 1) * (r1 - r0 + 1));
    for r in r0..=r1 {
        out.extend((c0..=c1).map(|c| u16::from_le_bytes([data[(r * w + c) * 2], data[(r * w + c) * 2 + 1]]) as f32 / 4.0));
    }
    Some((step, (c0 as f32 - cx) * step, (cz - r0 as f32) * step, c1 - c0 + 1, out))
}

fn json(routes: &[Route], trees: &[[f32; 2]], hills: Option<(f32, f32, f32, usize, Vec<f32>)>) -> String {
    let mut out = String::from("{\"routes\":[");
    for (i, r) in routes.iter().enumerate() {
        let _ = write!(out, "{}{{\"len\":{:.2}", if i > 0 { "," } else { "" }, r.length);
        let column = |i: usize| r.line.iter().map(|p| p[i]).collect::<Vec<_>>();
        numbers(&mut out, "d", &column(0), 1);
        numbers(&mut out, "x", &column(1), 1);
        numbers(&mut out, "z", &column(2), 1);
        numbers(&mut out, "edges", &r.edges.concat(), 1);
        numbers(&mut out, "sp", &r.splits, 1);
        out.push('}');
    }
    out.push(']');
    numbers(&mut out, "trees", &trees.concat(), 0);
    match hills {
        Some((step, x, z, w, v)) => {
            let _ = write!(out, ",\"hills\":{{\"step\":{step:.3},\"x\":{x:.1},\"z\":{z:.1},\"w\":{w}");
            numbers(&mut out, "h", &v, 1);
            out.push_str("}}");
        }
        None => out.push_str(",\"hills\":null}"),
    }
    out
}

fn location(path: &Path, dir: &Path) -> io::Result<Vec<Entry>> {
    let mut a = Archive::open(path)?;
    let mut folders: Vec<String> = a.items.iter().filter(|i| i.name == "progress_track.xml").map(|i| i.folder.clone()).collect();
    folders.sort();
    let mut routes = Vec::new();
    let mut failed = None;
    for f in &folders {
        match route(&mut a, f) {
            Ok(r) => routes.push(r),
            Err(e) => failed = Some(e),
        }
    }
    if routes.is_empty() {
        return Err(failed.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no stages in it")));
    }
    // The woods and hills are extras: a stage without them still has its road.
    let woods = a.read(&routes[0].folder, "trees.bin").map(|b| trees(&b, &routes)).unwrap_or_default();
    let land = a.read("", "landscape.heightfield").ok().and_then(|b| hills(&b, &routes));
    let place = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    fs::write(dir.join(format!("{place}.json")), json(&routes, &woods, land))?;
    Ok(routes.iter().enumerate().map(|(i, r)| Entry { length: r.length, start_z: r.start[1], place: place.clone(), route: i }).collect())
}

/// Makes every map from the archives in the game's `locations` folder. `report` gets a line per
/// archive; new maps can be found from then on.
pub fn build(game: &Path, dir: &Path, report: &dyn Fn(String)) -> io::Result<()> {
    let mut archives: Vec<PathBuf> = fs::read_dir(game.join("locations"))?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "nefs")).collect();
    archives.sort();
    if archives.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no stage files there"));
    }
    fs::create_dir_all(dir)?;
    if let Ok(mut i) = INDEX.lock() {
        i.clear();
    }
    let mut text = format!("{EDITION}\n");
    let mut complete = true;
    for (n, path) in archives.iter().enumerate() {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        match location(path, dir) {
            Ok(entries) => {
                report(format!("{}/{} {name}: {} stages", n + 1, archives.len(), entries.len()));
                for e in &entries {
                    let _ = writeln!(text, "{}\t{}\t{}\t{}", e.length, e.start_z, e.place, e.route);
                }
                if let Ok(mut i) = INDEX.lock() {
                    i.extend(entries);
                }
            }
            Err(e) => {
                // Damaged or without stages: no use trying again. Anything else, such as a file in use, may pass.
                complete &= matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof);
                report(format!("{}/{} {name}: no map: {e}", n + 1, archives.len()));
            }
        }
    }
    if complete {
        text.push_str(DONE);
    }
    fs::write(dir.join("index.tsv"), text)
}

/// Named stages that have a map, out of all the names we know.
pub fn coverage() -> (usize, Vec<String>) {
    let stages = gamedata::stages();
    let missing: Vec<String> = stages.iter().filter(|(length, z, _)| find(*length, *z).is_none()).map(|s| s.2.clone()).collect();
    (stages.len() - missing.len(), missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nefs::tests::{archive, xml, E};

    fn e(name: &'static str, attrs: &[(&'static str, &str)], children: Vec<E>) -> E {
        E(name, String::new(), attrs.iter().map(|(k, v)| (*k, v.to_string())).collect(), children)
    }

    fn t(name: &'static str, text: &str) -> E {
        E(name, text.into(), vec![], vec![])
    }

    #[test]
    fn a_stage_file_becomes_a_map() {
        // A straight road along z, 1 km from start to finish, with gates every 100 m.
        let gates = (0..13).map(|i| e("gate", &[("distance", &(i * 100).to_string())], vec![t("crossing", &format!("5 1 {}", i * 100))])).collect();
        let split = |kind: &str, gate: &str| e("split", &[("type", kind), ("gate", gate)], vec![]);
        let route = e("route", &[], vec![split("start", "1"), split("shake_finish", "2"), split("time", "5"), split("finish", "11")]);
        let progress = xml(e("data", &[], vec![e("routes", &[], vec![route]), e("gates", &[], gates)]));
        let limit = |kind: &str, l: &str| e("waypoint", &[("type", kind), ("length", l)], vec![]);
        let gate = e("gate", &[], vec![t("position", "7 1 100"), t("normal", "-1 0 0"), e("waypoints", &[], vec![limit("right_track_limit", "4"), limit("left_track_limit", "0")])]);
        let ai = xml(e("data", &[], vec![e("track", &[], vec![e("gates", &[], vec![gate])])]));
        let mut woods = vec![0u8; 72];
        for p in [[20.0f32, 3.0, 300.0], [20.0, 0.0, 300.0], [9000.0, 3.0, 300.0]] {
            let mut r = vec![0u8; 96];
            for (i, v) in p.iter().enumerate() {
                r[44 + i * 4..48 + i * 4].copy_from_slice(&v.to_le_bytes());
            }
            woods.extend(r);
        }
        let (mut land, side) = (vec![0u8; 56], 201usize);
        for (at, v) in [(28, side), (32, side), (36, 10000), (40, 10000)] {
            land[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }
        land.extend((0..side * side).flat_map(|i| ((i / side * 4) as u16).to_le_bytes()));

        let game = std::env::temp_dir().join(format!("dirt-triggers-maps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&game);
        fs::create_dir_all(game.join("locations")).unwrap();
        fs::write(game.join("locations/nz.nefs"), archive("route_0", &[("progress_track.xml", progress), ("ai_track.xml", ai), ("trees.bin", woods), ("landscape.heightfield", land)])).unwrap();
        fs::write(game.join("locations/broken.nefs"), b"nonsense").unwrap();
        let dir = game.join("maps");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("drawn.tsv"), "1000\t100\tdrawn-nz\t4\n1500\t100\tdrawn-nz\t5\nnonsense\n").unwrap();
        assert!(!load(&dir));
        assert_eq!(find(1000.0, 99.0).unwrap().place, "drawn-nz");
        build(&game, &dir, &|_| {}).unwrap();
        assert!(load(&dir));
        let found = find(1000.0, 99.0).unwrap();
        assert_eq!((found.place.as_str(), found.route), ("nz", 0));
        // Drawn maps stay, for the stages the game's files have none for.
        assert_eq!(find(1500.0, 99.0).unwrap().route, 5);
        assert!(find(1000.0, 900.0).is_none() && find(1001.0, 99.0).is_none());
        let j = fs::read_to_string(dir.join("nz.json")).unwrap();
        assert!(j.contains("\"len\":1000.00,\"d\":[-100,0,100,") && j.contains("\"sp\":[400]"), "{}", &j[..200]);
        assert!(j.contains("\"edges\":[7,100,3,100]"));
        assert!(j.contains("\"trees\":[20,300]"));
        // 50 m between points; the first kept row is 2 km beyond the last gate, at z 3200.
        assert!(j.contains("\"hills\":{\"step\":50.000,\"x\":-2000.0,\"z\":3200.0,"), "{}", &j[j.find("hills").unwrap()..][..80]);
    }
}

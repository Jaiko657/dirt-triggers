//! Which car a run was driven in. The game sends no name, only engine numbers that some cars
//! share. What is left is told apart by the kind of stage, by which wheels are driven, by a ghost
//! of the same drive in the game's save, and in the end by the player (`cars.tsv` beside the runs).
use std::fs;
use std::io;
use std::path::Path;

use crate::gamedata;
use crate::ghosts;
use crate::recorder::field;

/// One line per answer: run, car.
const FILE: &str = "cars.tsv";

const F_SPEED: usize = 7;
/// Rear left, rear right, front left, front right.
const F_WHEELS: usize = 25;
const F_THROTTLE: usize = 29;
const F_BRAKE: usize = 31;
const F_MAX_RPM: usize = 63;
const F_IDLE_RPM: usize = 64;
const F_MAX_GEARS: usize = 65;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Car {
    pub name: String,
    pub class: String,
    /// The cars it can be, if the game's numbers leave more than one.
    pub maybe: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Driven {
    Front,
    Rear,
    All,
}

fn driven(class: &str) -> Driven {
    match class {
        "H1 FWD" | "H2 FWD" | "R2" | "F2 Kit Car" | "RX Super 1600S" => Driven::Front,
        "H2 RWD" | "H3 RWD" | "Group B RWD" | "Rally GT" | "Crosskarts" => Driven::Rear,
        _ => Driven::All,
    }
}

/// How much the front and the rear wheels spin faster than the car moves, on the throttle.
#[derive(Clone, Copy, Debug)]
pub struct Slip {
    front: f32,
    rear: f32,
}

impl Slip {
    pub const NONE: Slip = Slip { front: 0.0, rear: 0.0 };

    pub fn feed(&mut self, packet: &[u8]) {
        let speed = field(packet, F_SPEED).abs();
        if field(packet, F_THROTTLE) < 0.5 || field(packet, F_BRAKE) > 0.05 || speed > 30.0 {
            return;
        }
        let axle = |i: usize| ((field(packet, F_WHEELS + i).abs() + field(packet, F_WHEELS + i + 1).abs()) / 2.0 - speed).max(0.0);
        self.rear += axle(0);
        self.front += axle(2);
    }

    /// Front-wheel drive leaves 0.99 and more of the slip in front, four-wheel drive 0.4 to 0.7.
    fn driven(&self) -> Option<Driven> {
        let all = self.front + self.rear;
        (all > 50.0).then(|| match self.front / all {
            s if s > 0.85 => Driven::Front,
            s if s < 0.15 => Driven::Rear,
            _ => Driven::All,
        })
    }
}

/// Keeps the cars that fit, or all of them if none does.
fn keep(cars: &mut Vec<(String, String)>, fits: impl Fn(&str) -> bool) {
    if cars.iter().any(|c| fits(&c.1)) {
        cars.retain(|c| fits(&c.1));
    }
}

/// The drive to name.
pub struct Drive<'a> {
    pub id: &'a str,
    /// Any of its packets.
    pub packet: &'a [u8],
    pub slip: Slip,
    pub stage: &'a str,
    /// Its stage time, if it was finished.
    pub time: Option<f32>,
}

/// `dir` is where the runs are.
pub fn name(dir: &Path, drive: &Drive) -> Car {
    let p = drive.packet;
    let mut cars = gamedata::cars(field(p, F_MAX_RPM), field(p, F_IDLE_RPM), field(p, F_MAX_GEARS));
    if cars.len() > 1 {
        // Rallycross cars only drive on rallycross tracks, and no others do.
        let cross = drive.stage.starts_with("RX,");
        if cross || !drive.stage.starts_with("Unknown") && drive.stage != "DirtFish" {
            keep(&mut cars, |class| (class.starts_with("RX") || class == "Crosskarts") == cross);
        }
    }
    if let Some(d) = drive.slip.driven().filter(|_| cars.len() > 1) {
        keep(&mut cars, |class| driven(class) == d);
    }
    if cars.len() > 1 {
        let ghost = drive.time.and_then(|t| ghosts::car_of(dir, drive.stage, t));
        if let Some(car) = ghost.and_then(|g| cars.iter().position(|c| *c == g)) {
            cars = vec![cars.swap_remove(car)];
        }
    }
    let label = |c: &(String, String)| if cars.iter().filter(|o| o.0 == c.0).count() > 1 { format!("{}, {}", c.0, c.1) } else { c.0.clone() };
    let maybe: Vec<String> = cars.iter().map(label).collect();
    let picked = (cars.len() > 1).then(|| picked(dir, drive.id, &maybe)).flatten();
    match (picked, cars.as_slice()) {
        (Some(i), _) => Car { name: cars[i].0.clone(), class: cars[i].1.clone(), maybe },
        (None, []) => Car { name: "Unknown car".into(), ..Car::default() },
        (None, [one]) => Car { name: one.0.clone(), class: one.1.clone(), maybe: Vec::new() },
        (None, more) => {
            let mut classes: Vec<&str> = more.iter().map(|c| c.1.as_str()).collect();
            classes.dedup();
            Car { name: maybe.join(" or "), class: classes.join(" or "), maybe }
        }
    }
}

/// Whether two classes can be the same, when one car is not certain.
pub fn same_class(a: &str, b: &str) -> bool {
    a == b || a.split(" or ").any(|a| b.split(" or ").any(|b| a == b))
}

fn answers(dir: &Path) -> io::Result<Vec<(String, String)>> {
    match fs::read_to_string(dir.join(FILE)) {
        Ok(s) => Ok(s.lines().filter_map(|l| l.split_once('\t').map(|(a, b)| (a.into(), b.into()))).collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// The player's answer: for this run, or the one before it among the same cars, or the first after.
fn picked(dir: &Path, id: &str, maybe: &[String]) -> Option<usize> {
    let all = answers(dir).unwrap_or_default();
    let fits = || all.iter().filter_map(|(run, car)| Some((run.as_str(), maybe.iter().position(|m| m == car)?)));
    fits().filter(|a| a.0 <= id).max_by_key(|a| a.0).or_else(|| fits().min_by_key(|a| a.0)).map(|a| a.1)
}

/// Notes which car a run was driven in.
pub fn pick(dir: &Path, id: &str, car: &str) -> io::Result<()> {
    let mut all = answers(dir)?;
    all.retain(|a| a.0 != id);
    all.push((id.into(), car.into()));
    let part = dir.join("cars.tsv.part-new");
    fs::write(&part, all.iter().map(|(a, b)| format!("{a}\t{b}\n")).collect::<String>())?;
    fs::rename(part, dir.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(numbers: [f32; 3], front: f32, rear: f32) -> Vec<u8> {
        let mut f = [0f32; 66];
        f[F_SPEED] = 10.0;
        f[F_WHEELS..F_WHEELS + 4].copy_from_slice(&[rear, rear, front, front]);
        f[F_THROTTLE] = 1.0;
        [f[F_MAX_RPM], f[F_IDLE_RPM], f[F_MAX_GEARS]] = numbers;
        f.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn slip(p: &[u8]) -> Slip {
        let mut s = Slip::NONE;
        (0..100).for_each(|_| s.feed(p));
        s
    }

    const DELTA_208: [f32; 3] = [890.118, 167.552, 5.0];
    const FABIA_POLO: [f32; 3] = [774.926, 178.024, 5.0];

    #[test]
    fn the_stage_and_the_driven_wheels_tell_cars_apart() {
        let dir = std::env::temp_dir().join("dirt-triggers-whichcar-none");
        let named = |numbers, front, rear, stage| {
            let p = packet(numbers, front, rear);
            name(&dir, &Drive { id: "1", packet: &p, slip: slip(&p), stage, time: None }).name
        };
        assert_eq!(named(DELTA_208, 14.0, 13.0, "ES, Ribadelles, A"), "Lancia Delta S4");
        assert_eq!(named(DELTA_208, 14.0, 10.0, "ES, Ribadelles, A"), "Peugeot 208 R2");
        assert_eq!(named(DELTA_208, 14.0, 13.0, "RX, NO, Hell"), "Lancia Delta S4 RX");
        assert_eq!(named([837.758, 178.024, 5.0], 10.0, 14.0, "ES, Ribadelles, A"), "Fiat 131 Abarth Rally");
        // Nothing to go by yet.
        assert_eq!(named(DELTA_208, 10.0, 10.0, "ES, Ribadelles, A"), "Lancia Delta S4 or Peugeot 208 R2");
        assert_eq!(named([1.0, 2.0, 3.0], 10.0, 10.0, "RX, NO, Hell"), "Unknown car");
        assert!(same_class("R2 or Group B 4WD", "R2") && !same_class("R5", "R2"));
    }

    #[test]
    fn the_players_answer_names_the_runs_that_follow() {
        let dir = std::env::temp_dir().join(format!("dirt-triggers-whichcar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = packet(FABIA_POLO, 14.0, 14.0);
        let named = |id| name(&dir, &Drive { id, packet: &p, slip: slip(&p), stage: "ES, Ribadelles, A", time: None });
        let car = named("20261228-1");
        assert_eq!((car.name.as_str(), car.class.as_str(), car.maybe.len()), ("Skoda Fabia R5 or Volkswagen Polo GTI R5", "R5", 2));
        pick(&dir, "20261228-2", "Skoda Fabia R5").unwrap();
        pick(&dir, "20261228-4", "Skoda Fabia R5").unwrap();
        pick(&dir, "20261228-4", "Volkswagen Polo GTI R5").unwrap();
        for (id, car) in [("20261228-1", "Skoda Fabia R5"), ("20261228-3", "Skoda Fabia R5"), ("20261228-4", "Volkswagen Polo GTI R5"), ("20261228-5", "Volkswagen Polo GTI R5")] {
            let c = named(id);
            assert_eq!((c.name.as_str(), c.maybe.len()), (car, 2), "{id}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

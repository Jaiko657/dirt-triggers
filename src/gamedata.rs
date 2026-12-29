//! Names for cars and stages, looked up from numbers the game sends.
//! Tables from ErlerPhilipp/dr2_logger (MIT), see src/data/README.md.

const CARS: &str = include_str!("data/cars.tsv");
const VEHICLES: &str = include_str!("data/vehicles.tsv");
const TRACKS: &str = include_str!("data/tracks.tsv");

/// How hard a car should feel. `Mid` leaves the settings as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feel {
    Light,
    Mid,
    Strong,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Car {
    pub name: String,
    pub class: String,
    pub feel: Feel,
}

fn feel_of(class: &str) -> Feel {
    match class {
        "H1 FWD" | "H2 FWD" | "R2" | "Crosskarts" | "RX Super 1600S" => Feel::Light,
        "Group B RWD" | "Group B 4WD" | "RX Group B" | "R5" | "2000cc 4WD" | "RX Supercars" | "RX Supercars 2019" => Feel::Strong,
        _ => Feel::Mid,
    }
}

/// Finds the car from the engine numbers in a packet (as sent: revs divided by 10).
/// Several cars can share the same numbers; their names are joined.
pub fn car(max_rpm_raw: f32, idle_rpm_raw: f32, max_gears: f32) -> Option<Car> {
    let mut found: Option<Car> = None;
    for line in CARS.lines() {
        let mut f = line.split('\t');
        let (Some(class), Some(max), Some(idle), Some(gears), Some(name)) = (f.next(), f.next(), f.next(), f.next(), f.next()) else { continue };
        let (Ok(max), Ok(idle), Ok(gears)) = (max.parse::<f32>(), idle.parse::<f32>(), gears.parse::<f32>()) else { continue };
        if (max - max_rpm_raw).abs() < 0.5 && (idle - idle_rpm_raw).abs() < 0.5 && gears == max_gears.round() {
            match &mut found {
                None => found = Some(Car { name: name.to_string(), class: class.to_string(), feel: feel_of(class) }),
                Some(c) => {
                    if !c.name.split(" / ").any(|n| n == name) {
                        c.name = format!("{} / {}", c.name, name);
                    }
                    // Cars that share numbers but not a class: stay neutral.
                    if feel_of(class) != c.feel {
                        c.feel = Feel::Mid;
                    }
                }
            }
        }
    }
    found
}

/// Every car with these engine numbers: name, class.
pub fn cars(max_rpm_raw: f32, idle_rpm_raw: f32, max_gears: f32) -> Vec<(String, String)> {
    let same = |l: &&str| {
        let n: Vec<f32> = l.split('\t').skip(1).take(3).filter_map(|v| v.parse().ok()).collect();
        matches!(n[..], [max, idle, gears] if (max - max_rpm_raw).abs() < 0.5 && (idle - idle_rpm_raw).abs() < 0.5 && gears == max_gears.round())
    };
    CARS.lines().filter(same).filter_map(|l| Some((l.split('\t').nth(4)?.into(), l.split('\t').next()?.into()))).collect()
}

/// Name and class of a car from its number in the game's ghosts.
pub fn vehicle(number: u32) -> Option<(&'static str, &'static str)> {
    VEHICLES.lines().find_map(|l| {
        let mut f = l.split('\t');
        let (n, class, name) = (f.next()?, f.next()?, f.next()?);
        (n.parse() == Ok(number)).then_some((name, class))
    })
}

/// Finds the stage from its length and where the car starts. Reversed stages share a length.
pub fn track(length: f32, start_z: f32) -> Option<String> {
    let mut same_length: Vec<(f32, &str)> = Vec::new();
    for line in TRACKS.lines() {
        let mut f = line.split('\t');
        let (Some(len), Some(z), Some(name)) = (f.next(), f.next(), f.next()) else { continue };
        let (Ok(len), Ok(z)) = (len.parse::<f32>(), z.parse::<f32>()) else { continue };
        if (len - length).abs() < 0.05 {
            same_length.push((z, name));
        }
    }
    same_length
        .into_iter()
        .min_by(|a, b| (a.0 - start_z).abs().total_cmp(&(b.0 - start_z).abs()))
        .map(|(_, name)| name.to_string())
}

/// The stage's name, or its length if we have none.
pub fn stage_name(length: f32, start_z: f32) -> String {
    track(length, start_z).unwrap_or_else(|| format!("Unknown stage ({:.1} km)", length / 1000.0))
}

/// Every stage we have a name for: length, where the car starts, name.
pub fn stages() -> Vec<(f32, f32, String)> {
    TRACKS
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_parse_completely() {
        assert_eq!(CARS.lines().filter(|l| l.split('\t').count() == 5).count(), CARS.lines().count());
        assert_eq!(TRACKS.lines().filter(|l| l.split('\t').count() == 3).count(), TRACKS.lines().count());
        assert_eq!(stages().len(), TRACKS.lines().count());
        assert!(CARS.lines().count() > 70 && TRACKS.lines().count() > 150);
    }

    #[test]
    fn finds_a_car_and_its_class() {
        let c = car(994.838, 125.664, 5.0).unwrap();
        assert_eq!(c.name, "Ford Escort Mk II");
        assert_eq!(c.class, "H2 RWD");
        assert_eq!(c.feel, Feel::Mid);
        assert!(car(123.0, 45.0, 6.0).is_none());
    }

    #[test]
    fn cars_with_the_same_numbers_are_joined() {
        let c = car(874.410, 209.440, 6.0).unwrap();
        assert!(c.name.contains("Volkswagen Polo R Supercar") && c.name.contains("Audi S1 EKS RX Quattro"), "{}", c.name);
        assert_eq!(c.name.matches("Audi S1").count(), 1);
        assert_eq!(c.feel, Feel::Strong);
    }

    #[test]
    fn every_numbered_car_is_in_the_table_of_cars() {
        let cars: Vec<(&str, &str)> = CARS.lines().map(|l| (l.split('\t').nth(4).unwrap(), l.split('\t').next().unwrap())).collect();
        let numbers: Vec<u32> = VEHICLES.lines().map(|l| l.split('\t').next().unwrap().parse().unwrap()).collect();
        assert_eq!(numbers.len(), cars.len());
        assert!(numbers.iter().all(|n| cars.contains(&vehicle(*n).unwrap())));
        assert_eq!(vehicle(600), Some(("Ford Fiesta R5 MKII", "R5")));
        assert_eq!(vehicle(1), None);
    }

    #[test]
    fn reversed_stages_are_told_apart_by_start() {
        assert_eq!(track(3601.23, 121.0).as_deref(), Some("DirtFish"));
        assert_eq!(track(5175.91, -131.0).as_deref(), Some("MC, Monte Carlo, Col de Turini – Descente"));
        assert_eq!(track(5175.91, -460.0).as_deref(), Some("MC, Monte Carlo, Gordolon – Courte montee"));
        assert!(track(42.0, 0.0).is_none());
    }
}

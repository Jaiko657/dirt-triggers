//! Checks the effects against real packets recorded from the game (see fixtures/README.md).
use xinput9_1_0::config::{Config, Preset};
use xinput9_1_0::effects::{Engine, Inputs};
use xinput9_1_0::telemetry::{Telemetry, FL, FR, RL, RR};

const DT: f32 = 0.0125;

fn load(name: &str) -> Vec<Telemetry> {
    let data = std::fs::read(format!("{}/fixtures/{name}.bin", env!("CARGO_MANIFEST_DIR"))).unwrap();
    data.chunks_exact(264).map(|p| Telemetry::parse(p).unwrap()).collect()
}

struct Frame {
    t: Telemetry,
    left: u8,
    right: u8,
    impact_seq: u32,
}

fn play(name: &str, preset: Preset) -> Vec<Frame> {
    let mut e = Engine::new(Config::preset(preset));
    load(name)
        .into_iter()
        .map(|t| {
            let out = e.update(&Inputs { telemetry: Some(&t), telemetry_age: 0.0, game_rumble: (0, 0), dt: DT, intensity: 1.0, enabled: true, clock: 0.0 });
            Frame { t, left: out.motor_left, right: out.motor_right, impact_seq: e.haptics.impact_seq }
        })
        .collect()
}

fn percentile(mut v: Vec<u8>, p: f32) -> u8 {
    v.sort();
    v[((v.len() - 1) as f32 * p) as usize]
}

#[test]
fn suspension_velocity_is_in_metres_per_second() {
    for name in ["fwd", "awd"] {
        let r = load(name);
        // Position is in mm, so its change over time should match velocity * 1000.
        let (mut moved, mut said) = (0.0f64, 0.0f64);
        for w in r.windows(2) {
            let dt = w[1].time - w[0].time;
            if dt > 0.005 && dt < 0.03 {
                moved += (((w[1].susp_pos[FL] - w[0].susp_pos[FL]) / dt / 1000.0) as f64).powi(2);
                said += (w[1].susp_vel[FL] as f64).powi(2);
            }
        }
        let ratio = (moved / said).sqrt();
        assert!((0.7..1.5).contains(&ratio), "{name}: {ratio}");
    }
}

#[test]
fn wheel_order_is_rear_first() {
    // Braking pitches the car forward: the rear unloads, the front compresses.
    let r = load("fwd");
    let mean = |c: &dyn Fn(&Telemetry) -> bool, w: [usize; 2]| {
        let v: Vec<f32> = r.iter().filter(|t| t.speed > 5.0 && c(t)).map(|t| (t.susp_pos[w[0]] + t.susp_pos[w[1]]) / 2.0).collect();
        v.iter().sum::<f32>() / v.len() as f32
    };
    let braking = |t: &Telemetry| t.brake > 0.5;
    let power = |t: &Telemetry| t.throttle > 0.9 && t.brake < 0.05;
    assert!(mean(&braking, [RL, RR]) + 10.0 < mean(&power, [RL, RR]));
    assert!(mean(&braking, [FL, FR]) > mean(&power, [FL, FR]));
}

#[test]
fn rumble_has_room_to_breathe() {
    for name in ["fwd", "awd"] {
        for preset in [Preset::Soft, Preset::Medium, Preset::Strong] {
            let f: Vec<Frame> = play(name, preset).into_iter().filter(|f| f.t.speed > 5.0).collect();
            let peak = percentile(f.iter().map(|f| f.left).collect(), 1.0);
            let usual = percentile(f.iter().map(|f| f.left).collect(), 0.5);
            assert!(peak as f32 > 3.0 * usual as f32, "{name} {preset:?}: hits {peak} vs usual {usual}");
            let (lo, hi) = (percentile(f.iter().map(|f| f.right).collect(), 0.1), percentile(f.iter().map(|f| f.right).collect(), 0.95));
            assert!(hi as f32 > 1.5 * lo as f32, "{name} {preset:?}: road {lo}..{hi}");
        }
    }
}

#[test]
fn recorded_crashes_are_the_strongest_moments() {
    for (name, at) in [("fwd", 138.56), ("awd", 75.32)] {
        let f = play(name, Preset::Medium);
        let max = f.iter().map(|f| f.left).max().unwrap();
        let crash = f.iter().filter(|f| (f.t.time - at).abs() < 0.08).map(|f| f.left).max().unwrap();
        assert!(crash as f32 >= 0.9 * max as f32, "{name}: crash {crash} max {max}");
    }
}

#[test]
fn hits_are_occasional() {
    for name in ["fwd", "awd"] {
        let f = play(name, Preset::Medium);
        let hits = f.last().unwrap().impact_seq;
        assert!((1..=60).contains(&hits), "{name}: {hits} hits in about 70 s");
    }
}

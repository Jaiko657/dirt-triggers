//! Replays recorded game packets through the effects engine and prints what the player would feel.
use xinput9_1_0::config::{Config, Preset};
use xinput9_1_0::effects::{BrakeState, Engine, Inputs, ThrottleState};
use xinput9_1_0::telemetry::Telemetry;

fn main() {
    for name in ["fwd", "awd"] {
        let data = std::fs::read(format!("fixtures/{name}.bin")).expect("fixture");
        let mut e = Engine::new(Config::preset(Preset::Medium));
        let (mut n, mut lock, mut spin, mut lim, mut hits, mut in_hit) = (0u32, 0u32, 0u32, 0u32, 0u32, false);
        let (mut l, mut r, mut road, mut writes, mut last) = (Vec::new(), Vec::new(), Vec::new(), 0u32, None);
        for (i, p) in data.chunks_exact(264).enumerate() {
            let t = Telemetry::parse(p).unwrap();
            let out = e.update(&Inputs { telemetry: Some(&t), telemetry_age: 0.0, game_rumble: (0, 0), dt: 0.0125, intensity: 1.0, enabled: true, clock: i as f32 * 0.0125 });
            if last != Some((out.left_trigger, out.right_trigger)) { writes += 1; }
            last = Some((out.left_trigger, out.right_trigger));
            if t.speed.abs() < 5.0 { continue; }
            n += 1;
            lock += (e.diag.brake == BrakeState::Lockup) as u32;
            spin += (e.diag.throttle == ThrottleState::Wheelspin) as u32;
            lim += (e.diag.throttle == ThrottleState::Limiter) as u32;
            let h = e.diag.impact > 0.5;
            hits += (h && !in_hit) as u32;
            in_hit = h;
            l.push(out.motor_left); r.push(out.motor_right); road.push((e.diag.road * 255.0) as u8);
        }
        let q = |v: &mut Vec<u8>, p: f32| { v.sort(); v[((v.len() - 1) as f32 * p) as usize] };
        let pc = |x: u32| 100.0 * x as f32 / n as f32;
        println!("{name}: moving {n} | lockup {:.1}% wheelspin {:.1}% limiter {:.1}% | impacts {hits} | trigger changes {writes}", pc(lock), pc(spin), pc(lim));
        println!("   motor L p10/50/90/max {} {} {} {} | motor R {} {} {} {} | road {} {} {} {}", q(&mut l, 0.1), q(&mut l, 0.5), q(&mut l, 0.9), q(&mut l, 1.0), q(&mut r, 0.1), q(&mut r, 0.5), q(&mut r, 0.9), q(&mut r, 1.0), q(&mut road, 0.1), q(&mut road, 0.5), q(&mut road, 0.9), q(&mut road, 1.0));
    }
}

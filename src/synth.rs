//! Turns the engine's haptic frame into a waveform for the controller's two actuators.
//! They are driven as audio: useful range is roughly 40-250 Hz.
use std::f32::consts::TAU;

use crate::effects::HapticFrame;

const GAIN: f32 = 2.2;

struct Noise {
    seed: u32,
    lp: f32,
    hp: f32,
}

impl Noise {
    fn new(seed: u32) -> Self {
        Noise { seed, lp: 0.0, hp: 0.0 }
    }

    fn white(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    /// Noise between about 30 Hz and `cutoff`, level-matched so the cutoff changes the grain and not the strength.
    fn band(&mut self, cutoff: f32, rate: f32) -> f32 {
        let a = (TAU * cutoff / rate).min(1.0);
        self.lp += (self.white() - self.lp) * a;
        self.hp += (self.lp - self.hp) * (TAU * 30.0 / rate);
        (self.lp - self.hp) * 0.8 / (a / (2.0 - a)).sqrt()
    }
}

pub struct Synth {
    rate: f32,
    noise: [Noise; 2],
    road: [f32; 2],
    slip: f32,
    engine: f32,
    engine_phase: f32,
    slip_phase: f32,
    impact: [f32; 2],
    impact_age: f32,
    shift: f32,
    shift_age: f32,
    seen: Option<(u32, u32)>,
}

impl Synth {
    pub fn new(rate: f32) -> Self {
        Synth {
            rate,
            noise: [Noise::new(0x1234_5678), Noise::new(0x9ABC_DEF1)],
            road: [0.0; 2],
            slip: 0.0,
            engine: 0.0,
            engine_phase: 0.0,
            slip_phase: 0.0,
            impact: [0.0; 2],
            impact_age: 1.0,
            shift: 0.0,
            shift_age: 1.0,
            seen: None,
        }
    }

    /// Call once per audio block, before `next`.
    pub fn events(&mut self, f: &HapticFrame) {
        let now = (f.impact_seq, f.shift_seq);
        if let Some(seen) = self.seen {
            if seen.0 != now.0 {
                self.impact = [f.impact.0, f.impact.1];
                self.impact_age = 0.0;
            }
            if seen.1 != now.1 {
                self.shift = f.shift;
                self.shift_age = 0.0;
            }
        }
        self.seen = Some(now);
    }

    pub fn next(&mut self, f: &HapticFrame) -> [f32; 2] {
        let dt = 1.0 / self.rate;
        let k = dt / 0.008;
        self.road[0] += (f.road.0 - self.road[0]) * k;
        self.road[1] += (f.road.1 - self.road[1]) * k;
        self.slip += (f.slip - self.slip) * k;
        self.engine += (f.engine - self.engine) * k;

        self.engine_phase = (self.engine_phase + f.engine_hz.clamp(40.0, 220.0) * dt).fract();
        self.slip_phase = (self.slip_phase + 38.0 * dt).fract();
        let engine = (self.engine_phase * TAU).sin() * self.engine;
        // Tyres grabbing and letting go: noise chopped at 38 Hz.
        let chop = 0.5 + 0.5 * (self.slip_phase * TAU).sin();

        self.impact_age += dt;
        self.shift_age += dt;
        let ia = self.impact_age;
        let thump_env = (ia / 0.003).min(1.0) * if ia < 0.05 { 1.0 } else { (-(ia - 0.05) / 0.07).exp() };
        let thump = if ia < 0.6 { (TAU * (55.0 * ia + 25.0 * 0.05 * (1.0 - (-ia / 0.05).exp()))).sin() } else { 0.0 };
        let sa = self.shift_age;
        // Two quick clunks: out of one gear, into the next.
        let click = |t: f32| if (0.0..0.03).contains(&t) { (TAU * 110.0 * t).sin() * (1.0 - t / 0.03) } else { 0.0 };
        let shift = (click(sa) * 0.7 + click(sa - 0.045)) * self.shift;

        let grain = 60.0 + (f.speed * 4.0).clamp(0.0, 140.0);
        let duck = 1.0 - 0.8 * (self.impact[0].max(self.impact[1]) * 2.0).min(1.0) * if ia < 0.6 { thump_env } else { 0.0 };
        let mut out = [0.0; 2];
        for i in 0..2 {
            let n = self.noise[i].band(grain, self.rate);
            let base = n * self.road[i] + n * chop * self.slip * 1.4 + engine;
            let crunch = n * (-ia / 0.02).exp() * 0.5;
            let hit = if ia < 0.6 { (thump + crunch) * thump_env * self.impact[i] } else { 0.0 };
            out[i] = ((base * duck + hit + shift) * GAIN).tanh();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(s: &mut Synth, f: &HapticFrame, n: usize) -> Vec<[f32; 2]> {
        s.events(f);
        (0..n).map(|_| s.next(f)).collect()
    }

    fn rms(v: &[[f32; 2]], ch: usize) -> f32 {
        (v.iter().map(|x| x[ch] * x[ch]).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn silent_when_nothing_happens() {
        let mut s = Synth::new(48000.0);
        assert!(render(&mut s, &HapticFrame::default(), 48000).iter().all(|x| x[0] == 0.0 && x[1] == 0.0));
    }

    #[test]
    fn road_is_felt_on_the_side_it_happens() {
        let mut s = Synth::new(48000.0);
        let v = render(&mut s, &HapticFrame { road: (0.2, 0.02), speed: 20.0, ..Default::default() }, 48000);
        assert!(rms(&v, 0) > 4.0 * rms(&v, 1));
    }

    #[test]
    fn grain_changes_with_speed_but_strength_does_not() {
        let level = |speed| {
            let mut s = Synth::new(48000.0);
            rms(&render(&mut s, &HapticFrame { road: (0.1, 0.1), speed, ..Default::default() }, 96000), 0)
        };
        let (slow, fast) = (level(5.0), level(40.0));
        assert!((slow / fast - 1.0).abs() < 0.45, "slow {slow} fast {fast}");
    }

    #[test]
    fn impact_plays_once_and_beats_the_road() {
        let mut s = Synth::new(48000.0);
        let mut f = HapticFrame { road: (0.08, 0.08), speed: 20.0, ..Default::default() };
        let before = rms(&render(&mut s, &f, 24000), 0);
        f.impact = (0.4, 0.2);
        f.impact_seq = 1;
        let hit = render(&mut s, &f, 4800);
        assert!(rms(&hit, 0) > 2.0 * before, "hit {} road {before}", rms(&hit, 0));
        assert!(rms(&hit, 0) > rms(&hit, 1));
        render(&mut s, &f, 48000);
        assert!(rms(&render(&mut s, &f, 24000), 0) < before * 1.3);
    }

    #[test]
    fn first_frame_does_not_replay_old_events() {
        let mut s = Synth::new(48000.0);
        let f = HapticFrame { impact: (1.0, 1.0), impact_seq: 9, shift: 1.0, shift_seq: 4, ..Default::default() };
        assert!(render(&mut s, &f, 4800).iter().all(|x| x[0] == 0.0));
    }

    #[test]
    fn stays_in_range_at_full_blast() {
        let mut s = Synth::new(48000.0);
        s.events(&HapticFrame::default());
        let f = HapticFrame { road: (1.0, 1.0), speed: 60.0, engine: 1.0, engine_hz: 900.0, slip: 1.0, impact: (1.0, 1.0), impact_seq: 1, shift: 1.0, shift_seq: 1 };
        assert!(render(&mut s, &f, 48000).iter().flatten().all(|x| x.is_finite() && x.abs() <= 1.0));
    }
}

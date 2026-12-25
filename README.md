# dirt-triggers

PS5 controller trigger effects and haptics for **DiRT Rally 2.0** on PC. It runs next to the game and loads nothing into it.

Based on [mixadze1/dr2-dualsense](https://github.com/mixadze1/dr2-dualsense) (MIT). Test recordings from
[Lyx20010228/rally-dualsense](https://github.com/Lyx20010228/rally-dualsense) (MIT).

## What you feel

| | |
|---|---|
| **Brake (L2)** | Firms up as you press and as you go faster. Pulses when the front wheels lock. |
| **Throttle (R2)** | Buzzes harder with more wheelspin, pulses at the rev limiter, kicks on gear changes. |
| **Grips** | Road texture, tyre scrub, handbrake slides, gear clunks, bumps and crashes, on the side they happen. |
| **Light bar** | Rev meter, flashing red at the limiter. |

By USB cable the grips use the controller's fine haptics. By Bluetooth they use normal rumble.
PS4 controllers work in the game through Steam Input, without these effects.

## Set up

1. Install the game and start it once.
2. Run `dirt-triggers --setup`. It switches on telemetry (keeping a backup) and prints the Steam launch option to paste.
3. Follow the two controller settings it prints.

After that, just start the game from Steam. Do not run DS4Windows or DSX at the same time.

`dirt-triggers --demo` plays every effect without the game. `dirt-triggers --check` shows what is working.

## Adjust

Tap the **mute button** to step through 100%, 60%, 30% and off. For more, edit `dr2_dualsense.ini` next to the program;
changes apply immediately.

## Build and test

```
cargo build --release      # target/release/dirt-triggers.exe
cargo build && cargo test
cargo run --release --example replay   # statistics on the recorded drives
```

## DLL mode (optional)

The original project's method: a DLL in the game folder that replaces Steam Input. How the game's online modes treat it is
unknown, so the app above is the default. Build with `cargo build --release --lib --no-default-features`, then run
`scripts/install-dll.ps1` and turn Steam Input **off**. DLL mode uses normal rumble only.

## Changed from the original

- Suspension speed was read in the wrong unit (mm/s as m/s), which held rumble at maximum for most of a stage.
- Crashes are detected from sudden deceleration, and hits, slides and shifts are no longer muted off the throttle.
- New: standalone app, fine haptics, speed-sensitive brake, gear kick, handbrake scrub, tests on real recordings.

# Notes for coding agents

Windows-only Rust project. It drives a PS5 DualSense from DiRT Rally 2.0's UDP telemetry. Read `README.md` first.

## Commands

```
cargo build --release --bin dirt-triggers   # the app
cargo build && cargo test                   # tests need the debug build first (tests/dll_exports.rs loads the DLL)
cargo run --release --example replay        # what the recorded drives would feel like
cargo build --release --lib --no-default-features   # the optional DLL
```

## Layout

- `src/app/main.rs`: the `dirt-triggers` program: `--setup`, `--demo`, `--check`, `--follow`, and the Steam launch wrapper.
- `src/runtime.rs`: telemetry thread and controller thread, shared by the app and the DLL.
- `src/effects.rs`: telemetry in, trigger and haptic state out. All feel tuning is here and in `src/config.rs`.
- `src/telemetry.rs`, `src/udp.rs`: the game's 264-byte packet.
- `src/gamedata.rs`, `src/data/`: car and stage names from numbers in the packet; the car class sets the feel (`effects::tune`).
- `src/recorder.rs`: saves each stage run as raw packets in `runs/` next to the program.
- `src/runs.rs`, `src/report.html`: `--runs`. Rust resamples each run by distance; the page (plain JS, no libraries) compares them.
- `src/live.rs`, `src/live.html`: the live map on localhost:8777. The telemetry thread feeds it; pages get the car over
  server-sent events and the runs to race from `/stage`.
- `src/explore.js`: the Explore view of the same page: stages, runs, playback, notes. It uses the drawing code in `live.html`.
- `src/ghosts.rs`: the game's own ghosts, as runs without speed or pedals. Copies them from the save to `runs/ghosts.tsv`
  when the save is newer. Only `timed` ones are raced.
- `src/whichcar.rs`: which car a run was driven in, when several share the same engine numbers.
- `src/swap.rs`: races one of the game's own ghosts in the game: puts it in the save before the start, back out after.
- `src/maps.rs`, `src/nefs.rs`: stage maps made from the installed game's archives (`--maps`), one JSON file per location.
- `src/notes.rs`: the notes, `runs/notes.tsv`.
- `src/dualsense/`: HID device, output reports, trigger effect encodings.
- `src/haptics_audio.rs`, `src/synth.rs`: USB fine haptics, played as audio on the controller's channels 3 and 4.
- `src/setup.rs`: switches on telemetry in the game's `hardware_settings_config.xml`.
- `src/xinput.rs`, `src/lib.rs`: the DLL mode, a stand-in `xinput9_1_0.dll`. That is why the library has that name.
- `fixtures/`: real recorded drives. `tests/recordings.rs` checks the effects against them.

## Things that are easy to break

- **Steam hides the controller.** With Steam Input on, anything Steam starts cannot see the DualSense. The launch wrapper
  must not open the controller itself; it starts `--follow` outside Steam's process tree. Keep it that way.
- **The game must always start.** In the wrapper, nothing of ours may stop the game command from running.
- **No console in the wrapper.** After `FreeConsole` the standard handles are invalid, so child processes need explicit
  `Stdio::null()`.
- **Units.** Suspension velocity in the packet is mm/s. Check any new telemetry field against `fixtures/` before using it.
- **Feel changes need the recordings.** Run `cargo test` and the `replay` example before and after, and say in the commit
  what changed in the numbers. Nobody can review a feel change from code alone.
- **One instance.** The named mutex `dirt-triggers-running` decides who owns the controller and UDP port 20777.
- **Runs page.** Test it with made-up runs: `cargo run --example fake_runs -- <folder>`, then `dirt-triggers --runs <folder>`
  and open it in a browser. Look at it; the tests only cover the data.
- **Maps are mirrored if drawn as sent.** In the game's coordinates right is -x when z points up. Draw -x.
- **Game data stays on the player's PC.** Maps are made there. Do not commit maps or files from the game.
- **Drawn maps have no exact place.** The page aligns them with the car (`align` in `live.html`). Their distances drift by tens
  of metres, so never show times or splits from them.
- **The save is the player's.** `swap.rs` may only touch it with the game closed, must be able to undo every write (`race-undo`),
  and never puts in a ghost faster than the player's own, because the game could send it to its leaderboards.
  `cargo test real_save -- --ignored` runs it on a copy of a real save.
- **The save's key stays out of the repository.** It is read from `ghost-key.txt` next to the program.
- **Map files.** If their contents change, change `EDITION` in `src/maps.rs` so that they are made again.
- **Recorder.** A run ends when the stage clock goes back, not when packets stop: the game sends nothing while paused.

## Conventions

- No new dependencies without a good reason; the app is one small exe.
- Keep user-facing text short and plain. Log lines go through `log::write`.
- The original author's copyright line in `LICENSE` stays.

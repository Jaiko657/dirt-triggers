# dirt-triggers

PS5 controller trigger effects and haptics for **DiRT Rally 2.0** on PC. It runs next to the game and loads nothing into it.

A fork of [mixadze1/dr2-dualsense](https://github.com/mixadze1/dr2-dualsense) (MIT), which wrote the controller,
telemetry and effects code this is built on. Test recordings from
[Lyx20010228/rally-dualsense](https://github.com/Lyx20010228/rally-dualsense) (MIT). Car and stage names from
[ErlerPhilipp/dr2_logger](https://github.com/ErlerPhilipp/dr2_logger) (MIT). How to read the stage files was learned from
[ego.nefsedit](https://github.com/EgoEngineModding/ego.nefsedit) and
[Ego-Engine-Modding](https://github.com/EgoEngineModding/Ego-Engine-Modding) (both MIT).

Not affiliated with Codemasters, Electronic Arts, Sony or Valve.

## What you feel

| | |
|---|---|
| **Brake (L2)** | Firms up as you press and as you go faster. Pulses when the front wheels lock. |
| **Throttle (R2)** | Buzzes harder with more wheelspin, pulses at the rev limiter, kicks on gear changes. |
| **Grips** | Road texture, tyre scrub, handbrake slides, gear clunks, bumps and crashes, on the side they happen. |
| **Light bar** | Rev meter, flashing red at the limiter. |
| **Small lights** | The gear: one to five lights (sixth also shows five), the outer two for reverse. |

The strength follows the car: a Group B or R5 car kicks and buzzes a little harder than a small front-wheel-drive
one. Cars the app does not know feel the same as before. Switch this off with `per_car = false`.

By USB cable the grips use the controller's fine haptics. By Bluetooth they use normal rumble.
PS4 controllers work in the game through Steam Input, without these effects.

## You need

- Windows 10 or 11
- DiRT Rally 2.0 on Steam
- A DualSense or DualSense Edge controller (a USB cable gives the best result)

## Install

Download the zip from the [latest release](https://github.com/Jaiko657/dirt-triggers/releases/latest) and unzip
`dirt-triggers.exe` into a folder of its own, for example `%LOCALAPPDATA%\dirt-triggers`. Its settings file and log are
written next to it.

The exe is not code-signed, so Windows SmartScreen may warn the first time you run it (More info > Run anyway), and some
antivirus programs are wary of small unsigned programs. Each release lists the file's SHA-256 so you can check your
download. If you would rather not run a downloaded exe, build it yourself with [Rust](https://rustup.rs):

```
cargo build --release      # target/release/dirt-triggers.exe
```

## Set up

1. Install the game and start it once, then close it.
2. Run `dirt-triggers --setup`. It switches on telemetry (keeping a backup) and prints the Steam launch option to paste.
3. In Steam, open the game's Properties > Controller and choose **Enable Steam Input**.
4. In the game's controller settings, turn vibration off. This app does it instead.

After that, just start the game from Steam. The game shows the controller as an Xbox controller; that is Steam Input
and is expected. Do not run DS4Windows or DSX at the same time.

`dirt-triggers --demo` plays every effect without the game. `dirt-triggers --check` shows what is working.

## Adjust

Tap the **mute button** to step through 100%, 60%, 30% and off. For more, edit `dr2_dualsense.ini` next to the program;
changes apply immediately.

## Live map

While the game runs, open **http://localhost:8777** in a browser on the same PC. The page shows:

- the whole stage from above, with its road, splits, woods and hills, and your car on it
- a close-up that turns with the car
- your best run on the stage as a ghost, your last run as a second one, and the gap in seconds
- every split, against your best

Click the small map (or press M) to swap the two, and scroll to zoom the close-up. Leave the page open: it connects again
by itself the next time you play. Only this PC can open it. The port, or switching it off, is under `[live]` in the settings file.

The maps are made from the stage files of your installed game the first time you play, in the background, and kept in the
`maps` folder next to the program. The game's files are only read. `dirt-triggers --maps` makes them again and lists any
stage it could not make. New Zealand, Australia, Poland, Argentina, Spain and the USA
have maps. The files of the other countries appear to be encrypted, so they are left alone, and rallycross is not supported
yet. A stage without a map draws itself as you drive.

For those stages the `maps` folder can also hold drawn maps, traced from pictures: `drawn.tsv` lists them (length, z of the
start, file, number of the road in it) and `drawn-*.json` has the roads. The page moves the road to fit where the car has
been, and uses your own line instead once you have finished the stage. None come with the program.

With the key for the game's save in `ghost-key.txt` next to the program, the game's own ghosts are copied to
`runs/ghosts.tsv` whenever the game has saved. Explore lists them next to your runs, and the live map races your fastest run or ghost in the class you drive.

### Explore

In the menus, or when you pause and press **E**, the page turns into a place to look around:

- every stage, also the ones you have not driven; drag to move the map and scroll to zoom
- your runs on it with time, gap, date and car, one against another (**vs**), and played back at up to 10 times speed
- the car of every run. The game sends only engine numbers, and a few cars share them: then pick the run and say which it was
- the road coloured by speed or by where you lost time, and the speed and gap along the stage
- notes: click a spot on the road and press **N**, or write one about the whole run. They can also show up while you drive.

It goes back to the live map as soon as you drive. Notes are in `runs/notes.tsv`.

### Race one of the game's own ghosts

The game always shows your fastest ghost. To chase another one, pick it in Explore and press **Race this ghost in the
game**, then close the game and start it from Steam. That one start is offline (only the game, not your PC), because online
the game goes back to your fastest ghost. When you close the game your own ghosts are put back, except where you just drove a
better one, and the next start is online again.

Any car whose own ghost on that stage is faster shows the one you picked. This changes the game's save, which is encrypted.
The key does not come with the program: without it in `ghost-key.txt` next to the program, the button is not there.

## Your runs

Every stage run of 10 seconds or more is saved in the `runs` folder next to the program (the newest 100
are kept, plus your best on each stage and any with a note).

```
dirt-triggers --runs
```

opens a page in your browser with every run by stage. Pick a run and it is compared with your best on that stage:

- where you lost and gained time, with the likely reason (braked earlier, slower through the corner, a stop)
- a map of the stage coloured by where the time went
- speed, gap and pedal charts that follow your pointer
- how much of the run was at full throttle, braking, on neither pedal, with wheels spinning or locked

The page is one file, `runs/runs.html`, and needs no internet. Recording is switched off with `enabled = false` under
`[recorder]` in the settings file.

## If something is wrong

- **No effects:** run `dirt-triggers --check` with the game closed. Then look at `dr2_dualsense.log` next to the program.
  Effects only run while you are driving, not in menus or replays.
- **The game does not start from Steam:** remove the launch option to confirm the game itself starts, then paste it again
  exactly as `--setup` printed it, with the quotes.
- **Controller not found:** close DS4Windows, DSX and Sony's firmware updater.

## How it works

The game sends its telemetry to `127.0.0.1:20777` about 80 times a second. The app reads it, works out the effects and
writes them straight to the controller, while Steam Input carries your steering and buttons to the game as usual.

With Steam Input on, Steam hides the PS5 controller from every program it starts. So the Steam launch option only starts
the game; the effects run in a second copy of the app (`--follow`) that is started outside Steam and stops with the game.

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
- New: gear lights, strength that follows the car, the run recorder with its page, and the live map with Explore.

## Status

Tested with a DualSense over USB in time trial. The run recorder is new: stage and car names come from a
community table and may be missing for some content, and rallycross laps are saved as separate runs. Bluetooth, the DualSense Edge and online modes have not been tested.

## Licence

MIT, see [LICENSE](LICENSE). The recordings in `fixtures/` and the tables in `src/data/` have their own notices in the README of each folder.

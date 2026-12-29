//! dirt-triggers: runs next to DiRT Rally 2.0 and drives the DualSense. Nothing is loaded into the game.
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Console::{FreeConsole, SetConsoleCtrlHandler};
use windows_sys::Win32::System::Threading::CreateMutexW;

use xinput9_1_0::dualsense::device;
use xinput9_1_0::telemetry::Telemetry;
use xinput9_1_0::setup::{processes, GAME};
use xinput9_1_0::{haptics_audio, log, maps, runs, runtime, setup, swap};

const DLL: &str = "xinput9_1_0.dll";
const RECORDING: &[u8] = include_bytes!("../../fixtures/fwd.bin");

const HELP: &str = "\
dirt-triggers - PS5 trigger and haptic effects for DiRT Rally 2.0

  dirt-triggers --setup          switch on game telemetry and show the Steam launch option
  dirt-triggers --demo           feel every effect without the game
  dirt-triggers --check          show what is connected and working
  dirt-triggers --runs           open a page of your saved stage runs, compared and explained
  dirt-triggers --maps           make the live map's stage maps again from the game's files
  dirt-triggers                  run until Ctrl+C
  dirt-triggers <game command>   start the game and stop with it (used by Steam)

Settings: dr2_dualsense.ini next to this program. Tap the controller's mute button to change strength.";

fn game_running() -> bool {
    processes().iter().any(|(_, p)| p == GAME)
}

fn first_instance() -> bool {
    let name: Vec<u16> = "dirt-triggers-running\0".encode_utf16().collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        !h.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

unsafe extern "system" fn on_close(_: u32) -> i32 {
    runtime::stop();
    std::process::exit(0);
}

fn start_effects(demo: bool) {
    runtime::APP_MODE.store(true, Ordering::Relaxed);
    runtime::NO_UDP.store(demo, Ordering::Relaxed);
    unsafe { SetConsoleCtrlHandler(Some(on_close), 1) };
    let shared = runtime::shared().clone();
    let _ = std::thread::Builder::new().name("haptics-audio".into()).spawn(move || haptics_audio::run(shared));
}

/// Windows ships a DLL with the same name, so look inside for our settings file's name.
fn is_our_dll(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.windows(17).any(|w| w == b"dr2_dualsense.ini"))
}

/// Starts a copy of this program outside Steam's process tree. With Steam Input on, Steam hides
/// the PS5 controller from everything it launches, this program included, so the effects must
/// run in a process Steam did not start. WMI creates it from its own service process.
fn start_follower() {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(exe) = std::env::current_exe() else { return };
    let line = format!("\"{}\" --follow", exe.display()).replace('\'', "''");
    // CreateFlags 8 is DETACHED_PROCESS: without it the new process gets a console, and where
    // Windows Terminal is the default terminal that shows up as a window flashing on screen.
    let script = format!(
        "$s = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly -Property @{{CreateFlags=[uint32]8}}; \
         Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine='{line}'; ProcessStartupInformation=$s}} | Out-Null"
    );
    let r = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    // No log here: the log file belongs to the effects process.
    let _ = r;
}

/// The effects process started by `start_follower`: waits for the game, stops with it.
fn follow() -> i32 {
    unsafe { FreeConsole() };
    if !first_instance() {
        return 1;
    }
    start_effects(false);
    let mut seen = false;
    let mut last_seen = Instant::now();
    // Two minutes for the game to appear, then 8 seconds of grace once it has gone.
    while last_seen.elapsed() < Duration::from_secs(if seen { 8 } else { 120 }) {
        if game_running() {
            seen = true;
            last_seen = Instant::now();
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    log::write(if seen { "game closed" } else { "game never appeared" });
    runtime::stop();
    0
}

/// Runs Steam's %command%. The game must start even if everything of ours fails.
fn wrap(args: &[String]) -> i32 {
    unsafe { FreeConsole() };
    let ours_in_game = Path::new(&args[0]).parent().is_some_and(|d| is_our_dll(&d.join(DLL)));
    if !ours_in_game {
        let _ = setup::enable_telemetry(20777);
        start_follower();
    }
    // With the game closed: put in the ghost chosen on the page, or clean up after a crash.
    let racer = (!game_running()).then(|| swap::Racer::new(&runtime::module_dir())).flatten();
    let offline = racer.as_ref().is_some_and(|r| std::panic::catch_unwind(|| r.before_game()).unwrap_or_else(|_| r.racing()));
    // FreeConsole above leaves our standard handles invalid, and inheriting them makes the spawn fail.
    let spawned = Command::new(&args[0])
        .args(&args[1..])
        .envs(swap::OFFLINE.into_iter().filter(|_| offline))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let code = match spawned.and_then(|mut c| c.wait()) {
        Ok(s) => s.code().unwrap_or(0),
        Err(_) => 1,
    };
    if let Some(r) = racer.filter(|r| r.racing()) {
        // The first process may only have been a starter.
        while game_running() {
            std::thread::sleep(Duration::from_secs(1));
        }
        r.after_game();
    }
    code
}

fn check() {
    println!("Controller:");
    let pads = device::enumerate();
    if pads.is_empty() {
        println!("  no PS5 controller found");
    }
    for p in &pads {
        println!("  DualSense over {}", if p.bluetooth { "Bluetooth (triggers and rumble)" } else { "USB" });
    }
    match haptics_audio::find() {
        Some((_, n)) if n >= 4 => println!("  fine haptics available"),
        Some((_, n)) => println!("  audio output has {n} channels, fine haptics need 4"),
        None => println!("  fine haptics not available (they need a USB cable)"),
    }
    println!("Game telemetry:");
    match setup::game_config().filter(|p| p.exists()).and_then(|p| std::fs::read_to_string(p).ok()) {
        None => println!("  game settings not found: install the game and start it once"),
        Some(x) => println!("  {}", if setup::patch(&x, 20777) == setup::Patch::AlreadyOn { "on" } else { "off: run --setup" }),
    }
    let clash: Vec<String> = processes().into_iter().map(|(_, p)| p).filter(|p| ["ds4windows.exe", "dsx.exe", "dualsensex.exe", "dr2ds.exe"].contains(&p.as_str())).collect();
    if !clash.is_empty() {
        println!("Close these, they fight over the controller: {}", clash.join(", "));
    }
}

/// Builds the runs page next to the recordings and opens it in the browser.
fn runs_cmd(dir: Option<&String>) -> i32 {
    let dir = dir.map(std::path::PathBuf::from).unwrap_or_else(runtime::runs_dir);
    let all = runs::load_all(&dir);
    println!("{} saved run{} in {}", all.len(), if all.len() == 1 { "" } else { "s" }, dir.display());
    for r in all.iter().rev().take(15) {
        println!("  {}  {}  {}  {}{}", r.id, runs::clock(r.time), r.track, r.car, if r.finished { "" } else { "  (not finished)" });
    }
    if std::fs::create_dir_all(&dir).is_err() {
        println!("Cannot create {}", dir.display());
        return 1;
    }
    let page = dir.join("runs.html");
    if let Err(e) = std::fs::write(&page, runs::page(&all)) {
        println!("Cannot write {}: {e}", page.display());
        return 1;
    }
    println!("Page: {}", page.display());
    if std::env::var_os("DIRT_TRIGGERS_NO_BROWSER").is_none() {
        let _ = Command::new("explorer.exe").arg(&page).spawn();
    }
    0
}

/// Makes the stage maps now. The live map does this by itself the first time.
fn maps_cmd(game: Option<&String>) -> i32 {
    let Some(game) = game.map(std::path::PathBuf::from).or_else(setup::game_dir) else {
        println!("DiRT Rally 2.0 not found. Give its folder: dirt-triggers --maps <folder>");
        return 1;
    };
    if let Err(e) = maps::build(&game, &runtime::maps_dir(), &|line| println!("  {line}")) {
        println!("Cannot make maps from {}: {e}", game.display());
        return 1;
    }
    let (found, missing) = maps::coverage();
    println!("{found} of {} named stages have a map.", found + missing.len());
    for name in missing {
        println!("  no map: {name}");
    }
    0
}

fn setup_cmd() {
    if game_running() {
        println!("Close DiRT Rally 2.0 first.");
        return;
    }
    match setup::enable_telemetry(20777) {
        Ok(m) => println!("1. Telemetry: {m}."),
        Err(e) => println!("1. Telemetry failed: {e}"),
    }
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    println!("2. In Steam, open DiRT Rally 2.0 > Properties > General > Launch options and paste:\n\n     \"{exe}\" %command%\n");
    println!("3. In Properties > Controller, choose Enable Steam Input.");
    println!("4. In the game's controller settings, turn vibration off (this app does it instead).");
}

fn demo() -> i32 {
    if !first_instance() {
        println!("dirt-triggers is already running. Close it (or the game) first.");
        return 1;
    }
    if device::enumerate().is_empty() {
        println!("No PS5 controller found. Plug it in with a USB cable and try again.");
        return 1;
    }
    start_effects(true);
    std::thread::sleep(Duration::from_millis(1500));
    let base = |speed: f32| Telemetry {
        speed,
        wheel_speed: [speed; 4],
        gear: 3.0,
        rpm: 4000.0,
        max_rpm: 7500.0,
        idle_rpm: 900.0,
        max_gears: 6.0,
        throttle: 0.3,
        ..Default::default()
    };
    type Step = (&'static str, f32, Box<dyn Fn(f32) -> Telemetry>);
    let steps: Vec<Step> = vec![
        ("Slow: press L2, the brake is light", 5.0, Box::new(move |_| base(3.0))),
        ("Fast: press L2 again, the brake is firmer", 5.0, Box::new(move |_| base(38.0))),
        ("Front wheels locked: hold L2, it pulses", 4.0, Box::new(move |_| Telemetry { brake: 1.0, throttle: 0.0, wheel_speed: [18.0, 18.0, 3.0, 3.0], ..base(20.0) })),
        ("Wheelspin: hold R2, it buzzes more and more", 5.0, Box::new(move |t| { let w = 8.0 * (1.4 + t * 0.25); Telemetry { throttle: 1.0, wheel_speed: [8.0, 8.0, w, w], ..base(8.0) } })),
        ("Rev limiter: hold R2", 3.0, Box::new(move |_| Telemetry { throttle: 1.0, rpm: 7450.0, ..base(20.0) })),
        ("Gear changes: hold R2, it kicks each time", 6.0, Box::new(move |t| Telemetry { throttle: 0.8, gear: 1.0 + (t as i32 % 6) as f32, ..base(20.0) })),
        ("Hits on the left", 4.0, Box::new(move |t| { let v = if t % 1.3 < 0.03 { 1.4 } else { 0.0 }; Telemetry { susp_vel: [v, 0.0, v, 0.0], ..base(20.0) } })),
        ("Hits on the right", 4.0, Box::new(move |t| { let v = if t % 1.3 < 0.03 { 1.4 } else { 0.0 }; Telemetry { susp_vel: [0.0, v, 0.0, v], ..base(20.0) } })),
    ];
    let shared = runtime::shared();
    let send = |t: Telemetry| {
        if let Ok(mut g) = shared.telemetry.lock() {
            *g = Some((t, Instant::now()));
        }
    };
    let mut clock = 0.0f32;
    for (name, secs, make) in &steps {
        println!("{name}");
        let start = Instant::now();
        while start.elapsed().as_secs_f32() < *secs {
            clock += 0.0125;
            send(Telemetry { time: clock, ..make(start.elapsed().as_secs_f32()) });
            std::thread::sleep(Duration::from_micros(12500));
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    println!("A real recorded drive, ending in a crash");
    // Paced against the clock: sleeping a fixed time per packet would run slow.
    let start = Instant::now();
    for (i, p) in RECORDING.chunks_exact(264).skip(1800).take(1500).enumerate() {
        if let Some(t) = Telemetry::parse(p) {
            send(t);
        }
        let due = Duration::from_micros(12500 * (i as u64 + 1));
        std::thread::sleep(due.saturating_sub(start.elapsed()));
    }
    runtime::stop();
    println!("Done.");
    0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None => {
            if !first_instance() {
                println!("dirt-triggers is already running.");
                1
            } else {
                log::echo(true);
                start_effects(false);
                match setup::enable_telemetry(20777) {
                    Ok(m) => println!("{m}"),
                    Err(e) => println!("telemetry setup failed: {e}"),
                }
                println!("Running. Press Ctrl+C to stop.");
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
        }
        Some("--setup") => {
            setup_cmd();
            0
        }
        Some("--check") => {
            check();
            0
        }
        Some("--demo") => demo(),
        Some("--follow") => follow(),
        Some("--runs") => runs_cmd(args.get(1)),
        Some("--maps") => maps_cmd(args.get(1)),
        Some(a) if a.starts_with('-') || a.starts_with('/') => {
            println!("{HELP}");
            0
        }
        Some(_) => wrap(&args),
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_own_dll_is_not_mistaken_for_ours() {
        let sys = std::path::Path::new(r"C:\Windows\System32").join(super::DLL);
        assert!(sys.exists());
        assert!(!super::is_our_dll(&sys));
    }
}

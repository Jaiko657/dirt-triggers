//! Writes a few made-up runs into a folder, to try the runs page without the game:
//! `cargo run --example fake_runs -- <folder>` then `dirt-triggers --runs <folder>`.
use xinput9_1_0::runs::fake_run;

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let runs: [(&str, f32, Option<f32>, f32); 4] = [
        ("20261224-193000", 0.93, None, 2000.0),
        ("20261225-201500", 1.0, None, 2000.0),
        ("20261226-101000", 0.97, None, 1200.0),
        ("20261226-103000", 1.02, Some(900.0), 2000.0),
    ];
    for (name, pace, crash, upto) in runs {
        std::fs::write(dir.join(format!("{name}.dtr")), fake_run(pace, crash, upto)).unwrap();
    }
    println!("wrote {} runs to {}", runs.len(), dir.display());
}

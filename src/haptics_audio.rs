//! Fine haptics over USB: the DualSense is a 4-channel sound card whose channels 3 and 4 are its actuators.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, SampleFormat};

use crate::log;
use crate::runtime::Shared;
use crate::synth::Synth;

pub fn is_controller_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("dualsense") || n.contains("wireless controller")
}

/// The controller's audio output and its channel count, if Windows exposes one.
pub fn find() -> Option<(cpal::Device, u16)> {
    let devices = cpal::default_host().output_devices().ok()?;
    for d in devices {
        // The friendly name puts the hardware name in brackets, so check the full description.
        let Ok(desc) = d.description() else { continue };
        let mut names = vec![desc.name().to_string(), desc.to_string()];
        names.extend(desc.driver().map(str::to_string));
        names.extend(desc.extended().map(str::to_string));
        if names.iter().any(|n| is_controller_name(n)) {
            let channels = d.default_output_config().map(|c| c.channels()).unwrap_or(0);
            return Some((d, channels));
        }
    }
    None
}

fn open(shared: &Arc<Shared>, failed: &Arc<AtomicBool>) -> Result<cpal::Stream, String> {
    let (dev, channels) = find().ok_or("the controller has no audio output")?;
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    if channels < 4 {
        return Err(format!("the controller's audio output has {channels} channels, 4 are needed"));
    }
    if cfg.sample_format() != SampleFormat::F32 {
        return Err(format!("unexpected sample format {}", cfg.sample_format()));
    }
    let mut synth = Synth::new(cfg.sample_rate() as f32);
    let ch = channels as usize;
    let (s, bad) = (shared.clone(), failed.clone());
    let mut frame = Default::default();
    let stream = dev
        .build_output_stream(
            cfg.into(),
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                if let Ok(g) = s.haptics.try_lock() {
                    frame = *g;
                }
                synth.events(&frame);
                for out in data.chunks_mut(ch) {
                    let [l, r] = synth.next(&frame);
                    out.fill(0.0);
                    if out.len() >= 4 {
                        out[2] = l;
                        out[3] = r;
                    }
                }
            },
            move |e| {
                if !matches!(e.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied) {
                    bad.store(true, Ordering::Relaxed);
                }
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// Keeps the haptic stream open while a USB controller is connected. Falls back to rumble otherwise.
pub fn run(shared: Arc<Shared>) {
    let failed = Arc::new(AtomicBool::new(false));
    let mut stream: Option<cpal::Stream> = None;
    let mut last_error = String::new();
    loop {
        let wanted = shared.usb.load(Ordering::Relaxed) && shared.hd_wanted.load(Ordering::Relaxed);
        if stream.is_some() && (!wanted || failed.load(Ordering::Relaxed)) {
            shared.hd_active.store(false, Ordering::Relaxed);
            stream = None;
            log::write("fine haptics off");
        } else if stream.is_none() && wanted {
            failed.store(false, Ordering::Relaxed);
            match open(&shared, &failed) {
                Ok(s) => {
                    stream = Some(s);
                    last_error.clear();
                    shared.hd_active.store(true, Ordering::Relaxed);
                    log::write("fine haptics on (USB audio channels 3 and 4)");
                }
                Err(e) => {
                    if e != last_error {
                        log::write(&format!("fine haptics unavailable, using rumble: {e}"));
                        last_error = e;
                    }
                    std::thread::sleep(Duration::from_secs(3));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn recognises_the_controller() {
        assert!(super::is_controller_name("Speakers (DualSense Wireless Controller)"));
        assert!(super::is_controller_name("Headphones (2- Wireless Controller)"));
        assert!(!super::is_controller_name("Speakers (Realtek(R) Audio)"));
    }
}

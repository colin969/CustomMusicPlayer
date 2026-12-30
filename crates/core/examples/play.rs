use std::path::PathBuf;
use std::time::{Duration, Instant};

use core::config::PlaybackConfig;
use core::engine::{Engine, sine_wave_wav};

fn main() -> anyhow::Result<()> {
    let mut gapless = true;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--gapless" {
            let value = args.next().unwrap_or_else(|| "on".to_string());
            gapless = match value.as_str() {
                "on" | "true" | "1" => true,
                "off" | "false" | "0" => false,
                other => anyhow::bail!("invalid --gapless value: {other} (use on|off)"),
            };
        } else {
            paths.push(PathBuf::from(arg));
        }
    }

    if paths.is_empty() {
        let path = std::env::temp_dir().join("cmp-tone.wav");
        std::fs::write(&path, sine_wave_wav(44100, 440.0, 2.0))?;
        paths.push(path);
    }

    let engine = Engine::new()?;
    engine.set_playback_config(PlaybackConfig {
        gapless_enabled: gapless,
        crossfade_ms: 0,
    });

    for path in &paths {
        engine.play_path(path, 0.0)?;
        println!("Playing {}", path.display());
    }

    let start = Instant::now();
    let mut last_print = Duration::ZERO;
    while !engine.is_finished() && start.elapsed() < Duration::from_secs(600) {
        let elapsed = engine.elapsed();
        if elapsed >= last_print + Duration::from_millis(500) {
            println!("elapsed {}s", elapsed.as_secs());
            last_print = elapsed;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("Finished");
    Ok(())
}

mod audio;
mod audio_pipeline;
mod bible;
mod brain;
mod config;
mod freeshow_api;
mod miskal_engine;
mod models;
mod ort_models;
mod server;
mod sherpa_ffi;
mod stt;
mod stt_manager;
mod ws;

use bible::{BibleIndex, ScriptureAction, ScriptureEngine};
use config::DaemonConfig;
use std::env;
use std::fs;
use std::path::Path;
use std::time::Instant;
use stt::{extract_text_events, load_tinyasr_models, open_tinyasr_session};

#[cfg(windows)]
fn lower_process_priority() {
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetPriorityClass(process: isize, priority_class: u32) -> i32;
    }
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    unsafe {
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(not(windows))]
fn lower_process_priority() {}

fn read_wav_pcm16_mono(path: &str) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read wav failed: {e}"))?;
    if bytes.len() < 44 {
        return Err("WAV file too small".to_string());
    }
    Ok(audio_pipeline::int16_le_to_f32(&bytes[44..]))
}

fn run_bench_tinyasr(wav_path: &str, cfg: &DaemonConfig) -> Result<(), String> {
    let t_boot = Instant::now();
    let models = load_tinyasr_models(&cfg.model_dir, cfg.threads)?;
    let mut session = open_tinyasr_session(&models, cfg)?;
    let boot_ms = t_boot.elapsed().as_millis();

    let bible_path = Path::new(&cfg.bibles_dir).join(&cfg.bible_file);
    let bible = BibleIndex::load_fsb(&bible_path).unwrap_or_else(|_| BibleIndex::fallback_basic());
    let mut engine = ScriptureEngine::new(cfg.cooldown_sec);

    let audio = read_wav_pcm16_mono(wav_path)?;
    let dur_s = audio.len() as f32 / 16_000.0;

    let t0 = Instant::now();
    let mut lines = Vec::new();
    let mut detected = Vec::new();
    for chunk in audio.chunks(1600) {
        let ev = session.push(chunk);
        let (finals, _) = extract_text_events(&ev);
        for line in finals {
            if let Some(ScriptureAction::Present(d)) = engine.process_text(&line, true, &bible) {
                detected.push(d.reference);
            }
            lines.push(line);
        }
    }
    let fin_ev = session.finish();
    let (finals, _) = extract_text_events(&fin_ev);
    for line in finals {
        if let Some(ScriptureAction::Present(d)) = engine.process_text(&line, true, &bible) {
            detected.push(d.reference);
        }
        lines.push(line);
    }
    let elapsed_s = t0.elapsed().as_secs_f32();
    println!(
        "TINYASR | threads={} | boot={}ms | audio={:.1}s | elapsed={:.2}s | RTF={:.4} | speed={:.1}x RT | RSS={:.1} MB",
        cfg.threads, boot_ms, dur_s, elapsed_s, elapsed_s / dur_s, dur_s / elapsed_s, server::current_rss_mb()
    );
    println!("TRANSCRIPT: {}", lines.join(" "));
    Ok(())
}

fn run_bench_sherpa(wav_path: &str, model_id: &str, model_type: &str, is_peel: bool, threads: usize) -> Result<(), String> {
    let dir = models::model_dir_for(model_id).ok_or_else(|| format!("{model_id} path unknown"))?;
    let t_boot = Instant::now();
    let mut eng = sherpa_ffi::SherpaOfflineEngine::load(&dir, model_type, threads, is_peel)?;
    let boot_ms = t_boot.elapsed().as_millis();

    let audio = read_wav_pcm16_mono(wav_path)?;
    let dur_s = audio.len() as f32 / 16_000.0;
    let t0 = Instant::now();
    let mut parts = Vec::new();
    for chunk in audio.chunks(16_000 * 15) {
        parts.push(eng.transcribe(chunk)?);
    }
    let elapsed_s = t0.elapsed().as_secs_f32();
    println!(
        "{} | threads={} | boot={}ms | audio={:.1}s | elapsed={:.2}s | RTF={:.4} | speed={:.1}x RT | RSS={:.1} MB",
        model_id.to_uppercase(),
        threads,
        boot_ms,
        dur_s,
        elapsed_s,
        elapsed_s / dur_s,
        dur_s / elapsed_s,
        server::current_rss_mb()
    );
    println!("TRANSCRIPT: {}", parts.join(" "));
    Ok(())
}

fn run_bench_kirinki(wav_path: &str, cfg: &DaemonConfig) -> Result<(), String> {
    let dir = models::model_dir_for("kirinki-110m")
        .ok_or_else(|| "kirinki-110m model path unknown".to_string())?;
    let t_boot = Instant::now();
    let mut engine = ort_models::KirinkiEngine::load(&dir, cfg.threads)?;
    let boot_ms = t_boot.elapsed().as_millis();
    let audio = read_wav_pcm16_mono(wav_path)?;
    let dur_s = audio.len() as f32 / 16_000.0;
    let t0 = Instant::now();
    let text = engine.transcribe(&audio)?;
    let elapsed_s = t0.elapsed().as_secs_f32();
    println!(
        "KIRINKI-110M | threads={} | boot={}ms | audio={:.1}s | elapsed={:.2}s | RTF={:.4} | speed={:.1}x RT | RSS={:.1} MB",
        cfg.threads, boot_ms, dur_s, elapsed_s, elapsed_s / dur_s, dur_s / elapsed_s, server::current_rss_mb()
    );
    println!("TRANSCRIPT: {text}");
    Ok(())
}

fn run_bench_minko(wav_path: &str, cfg: &DaemonConfig) -> Result<(), String> {
    let dir = models::model_dir_for("minko-voice-isolation")
        .ok_or_else(|| "minko-voice-isolation path unknown".to_string())?;
    let audio = read_wav_pcm16_mono(wav_path)?;
    let dur_s = audio.len() as f32 / 16_000.0;
    let (elapsed_s, rtf, windows, rms) = ort_models::bench_minko(&dir.join("voicelock_pit_int8.onnx"), &audio, cfg.threads)?;
    println!(
        "MINKO | threads={} | audio={:.1}s | windows={} | elapsed={:.2}s | RTF={:.4} | speed={:.1}x RT | RSS={:.1} MB | stem0_rms={:.4}",
        cfg.threads, dur_s, windows, elapsed_s, rtf, dur_s / elapsed_s, server::current_rss_mb(), rms
    );
    Ok(())
}

fn main() {
    lower_process_priority();
    let args: Vec<String> = env::args().collect();
    let cfg = DaemonConfig::load_or_create();

    if let Some(idx) = args.iter().position(|a| a == "--bench-minko") {
        let Some(wav_path) = args.get(idx + 1) else {
            eprintln!("Usage: freeshow-smart --bench-minko <path.wav>");
            std::process::exit(2);
        };
        if let Err(e) = run_bench_minko(wav_path, &cfg) {
            eprintln!("Minko bench failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(idx) = args.iter().position(|a| a == "--bench") {
        let Some(wav_path) = args.get(idx + 1) else {
            eprintln!("Usage: freeshow-smart --bench <path.wav> [--engine peel|parakeet|tinyasr|kirinki]");
            std::process::exit(2);
        };
        let eng = args
            .iter()
            .position(|a| a == "--engine")
            .and_then(|i| args.get(i + 1))
            .map(|s| s.as_str())
            .unwrap_or("peel");
        let res = match eng {
            "peel" | "peel-listen-1" => run_bench_sherpa(wav_path, "peel-listen-1", "transducer", true, 2),
            "parakeet" | "sherpa-parakeet-v2-en" => run_bench_sherpa(wav_path, "sherpa-parakeet-v2-en", "nemo_transducer", false, cfg.threads),
            "kirinki" | "kirinki-110m" => run_bench_kirinki(wav_path, &cfg),
            _ => run_bench_tinyasr(wav_path, &cfg),
        };
        if let Err(e) = res {
            eprintln!("Bench failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Err(e) = server::run_server(cfg) {
        eprintln!("FreeShow Smart backend failed: {e}");
        std::process::exit(1);
    }
}

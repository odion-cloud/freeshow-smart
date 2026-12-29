mod audio;
mod bible;
mod config;
mod freeshow_api;
mod models;
mod ort_models;
mod server;
mod stt;

use bible::{BibleIndex, ScriptureAction, ScriptureEngine};
use config::DaemonConfig;
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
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
    let pcm = &bytes[44..];
    let mut out = Vec::with_capacity(pcm.len() / 2);
    for chunk in pcm.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]);
        out.push(s as f32 / 32768.0);
    }
    Ok(out)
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
    let mut partials = 0usize;

    for chunk in audio.chunks(1600) {
        let ev = session.push(chunk);
        let (finals, partial) = extract_text_events(&ev);
        if partial.is_some() {
            partials += 1;
        }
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
    let rtf = if dur_s > 0.0 { elapsed_s / dur_s } else { 0.0 };
    let speed = if elapsed_s > 0.0 { dur_s / elapsed_s } else { 0.0 };

    println!(
        "TINYASR | threads={} | boot={}ms | audio={:.1}s | elapsed={:.2}s | RTF={:.3} | speed={:.1}x RT | RSS={:.1} MB | partials={}",
        cfg.threads,
        boot_ms,
        dur_s,
        elapsed_s,
        rtf,
        speed,
        server::current_rss_mb(),
        partials
    );
    println!("BIBLE: {} | DETECTED: {:?}", bible.name, detected);
    println!("TRANSCRIPT: {}", lines.join(" "));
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
    let rtf = if dur_s > 0.0 { elapsed_s / dur_s } else { 0.0 };
    let speed = if elapsed_s > 0.0 { dur_s / elapsed_s } else { 0.0 };

    println!(
        "KIRINKI-110M | threads={} | boot={}ms | audio={:.1}s | elapsed={:.2}s | RTF={:.4} | speed={:.1}x RT | RSS={:.1} MB",
        cfg.threads,
        boot_ms,
        dur_s,
        elapsed_s,
        rtf,
        speed,
        server::current_rss_mb()
    );
    println!("TRANSCRIPT: {text}");
    Ok(())
}

fn run_bench_minko(wav_path: &str, cfg: &DaemonConfig) -> Result<(), String> {
    let dir = models::model_dir_for("minko-voice-isolation")
        .ok_or_else(|| "minko-voice-isolation path unknown".to_string())?;
    let model_path = dir.join("voicelock_pit_int8.onnx");
    let audio = read_wav_pcm16_mono(wav_path)?;
    let dur_s = audio.len() as f32 / 16_000.0;
    let (elapsed_s, rtf, windows, rms) = ort_models::bench_minko(&model_path, &audio, cfg.threads)?;
    let speed = if elapsed_s > 0.0 { dur_s / elapsed_s } else { 0.0 };
    println!(
        "MINKO | threads={} | audio={:.1}s | windows={} | elapsed={:.2}s | RTF={:.4} | speed={:.1}x RT | RSS={:.1} MB | stem0_rms={:.4}",
        cfg.threads,
        dur_s,
        windows,
        elapsed_s,
        rtf,
        speed,
        server::current_rss_mb(),
        rms
    );
    Ok(())
}

/// Stdin/stdout JSONL worker for Kirinki-110M called by FreeShow's KirinkiTranscriber.
/// Protocol: line-delimited JSON commands `{ "cmd": "decode", "samples_len": N }` followed by N little-endian f32 bytes.
fn run_kirinki_worker(cfg: &DaemonConfig) -> Result<(), String> {
    let dir = models::model_dir_for("kirinki-110m")
        .ok_or_else(|| "kirinki-110m model path unknown".to_string())?;
    let mut engine = ort_models::KirinkiEngine::load(&dir, cfg.threads)?;
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out, r#"{{"type":"ready","engine":"kirinki-110m"}}"#);
    let _ = out.flush();

    let stdin = io::stdin();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        match msg.get("cmd").and_then(|x| x.as_str()).unwrap_or("") {
            "stop" => break,
            "decode" => {
                let count = msg.get("samples_len").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
                let mut buf = vec![0u8; count * 2];
                if reader.read_exact(&mut buf).is_err() {
                    break;
                }
                let samples: Vec<f32> = buf
                    .chunks_exact(2)
                    .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
                    .collect();
                let t0 = Instant::now();
                match engine.transcribe(&samples) {
                    Ok(text) => {
                        let ms = t0.elapsed().as_millis();
                        let resp = serde_json::json!({ "type": "result", "text": text, "ms": ms });
                        let _ = writeln!(out, "{resp}");
                        let _ = out.flush();
                    }
                    Err(e) => {
                        let resp = serde_json::json!({ "type": "error", "message": e });
                        let _ = writeln!(out, "{resp}");
                        let _ = out.flush();
                    }
                }
            }
            _ => {}
        }
    }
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
            eprintln!("Usage: freeshow-smart --bench <path.wav> [--engine tinyasr|kirinki]");
            std::process::exit(2);
        };
        let eng = args
            .iter()
            .position(|a| a == "--engine")
            .and_then(|i| args.get(i + 1))
            .map(|s| s.as_str())
            .unwrap_or("tinyasr");
        let res = match eng {
            "kirinki" | "kirinki-110m" => run_bench_kirinki(wav_path, &cfg),
            _ => run_bench_tinyasr(wav_path, &cfg),
        };
        if let Err(e) = res {
            eprintln!("Bench failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(idx) = args.iter().position(|a| a == "--worker") {
        let kind = args.get(idx + 1).map(|s| s.as_str()).unwrap_or("");
        if kind == "kirinki" || kind == "kirinki-110m" {
            if let Err(e) = run_kirinki_worker(&cfg) {
                eprintln!(r#"{{"type":"error","message":{}}}"#, serde_json::json!(e));
                std::process::exit(1);
            }
            return;
        }
    }

    if let Err(e) = server::run_server(cfg) {
        eprintln!("FreeShow Smart daemon failed: {e}");
        std::process::exit(1);
    }
}

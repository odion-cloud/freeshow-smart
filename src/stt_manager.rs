//! Unified native Rust STT Manager replacing Electron's TS SpeechToTextManager,
//! SherpaTranscriber/sherpaWorker, and TinyAsrTranscriber/tinyasrWorker.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::start_mic_capture;
use crate::audio_pipeline::{
    filter_hallucinations, normalize_quiet_audio, LiveSegmenter, SAMPLE_RATE,
};
use crate::config::DaemonConfig;
use crate::models::model_dir_for;
use crate::sherpa_ffi::SherpaOfflineEngine;
use crate::stt::{
    extract_text_events, load_tinyasr_models, open_tinyasr_session, open_tinyasr_session_with_mode,
    SessionHygiene,
};

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StartSttRequest {
    pub model: Option<String>,
    pub language: Option<String>,
    pub input_profile: Option<String>,
    pub strict_english_guard: Option<bool>,
    pub threads: Option<usize>,
    pub use_mic: Option<bool>,
    pub auto_present_mode: Option<String>,
    pub bible_file: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SttStatus {
    pub state: String,
    pub model: String,
    pub vad_state: String,
    pub scene: String,
    pub ewma_rtf: f32,
    pub last_error: Option<String>,
}

/// Thread-safe SSE broadcast hub so long-lived `/events` streams never block `/stt/audio`.
#[derive(Clone, Default)]
pub struct EventBus {
    subscribers: Arc<Mutex<Vec<SyncSender<String>>>>,
}

impl EventBus {
    pub fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = mpsc::sync_channel(128);
        self.subscribers.lock().unwrap().push(tx);
        rx
    }

    pub fn emit(&self, event: Value) {
        let payload = format!("data: {}\n\n", event);
        let mut subs = self.subscribers.lock().unwrap();
        subs.retain(|tx| match tx.try_send(payload.clone()) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_)) => true, // keep live client, shed oldest overflow
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        });
    }
}

enum WorkerCmd {
    Pause,
    Resume,
    Flush,
    Stop,
}

enum ActiveBackend {
    TinyAsr(tinyasr::Session<'static>),
    Sherpa(SherpaOfflineEngine),
}

// SAFETY: only accessed from the single STT worker thread.
unsafe impl Send for ActiveBackend {}

struct CachedTinyAsrModels(String, &'static tinyasr::Models);
// SAFETY: tinyasr::Models is immutable after load and only opened for sessions sequentially by the STT worker.
unsafe impl Send for CachedTinyAsrModels {}

pub struct SttManager {
    pub bus: EventBus,
    pub status: Arc<Mutex<SttStatus>>,
    pcm_sink: Arc<Mutex<Option<SyncSender<Vec<f32>>>>>,
    cmd_tx: Option<mpsc::Sender<WorkerCmd>>,
    stop_flag: Option<Arc<AtomicBool>>,
    worker_handle: Option<thread::JoinHandle<()>>,
    tinyasr_cache: Arc<Mutex<Option<CachedTinyAsrModels>>>,
}

impl SttManager {
    pub fn new(default_model: &str) -> Self {
        Self {
            bus: EventBus::default(),
            status: Arc::new(Mutex::new(SttStatus {
                state: "idle".to_string(),
                model: default_model.to_string(),
                vad_state: "listening".to_string(),
                scene: "speech".to_string(),
                ewma_rtf: 0.0,
                last_error: None,
            })),
            pcm_sink: Arc::new(Mutex::new(None)),
            cmd_tx: None,
            stop_flag: None,
            worker_handle: None,
            tinyasr_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub fn audio_sink(&self) -> Arc<Mutex<Option<SyncSender<Vec<f32>>>>> {
        self.pcm_sink.clone()
    }

    pub fn snapshot(&self) -> SttStatus {
        self.status.lock().unwrap().clone()
    }

    #[allow(dead_code)]
    pub fn push_audio(&self, samples: Vec<f32>) {
        if samples.is_empty() {
            return;
        }
        if let Ok(guard) = self.pcm_sink.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.try_send(samples);
            }
        }
    }

    pub fn pause(&self) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Pause);
        }
        let mut st = self.status.lock().unwrap();
        if st.state == "listening" {
            st.state = "paused".to_string();
            st.vad_state = "listening".to_string();
            self.bus.emit(json!({ "type": "interim", "text": "" }));
            self.bus.emit(json!({ "type": "status", "state": "paused", "vadState": "listening" }));
        }
    }

    pub fn resume(&self) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Resume);
        }
        let mut st = self.status.lock().unwrap();
        if st.state == "paused" {
            st.state = "listening".to_string();
            self.bus.emit(json!({ "type": "status", "state": "listening", "vadState": st.vad_state }));
        }
    }

    pub fn flush(&self) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Flush);
        }
    }

    pub fn set_scene(&self, scene: &str) {
        let mut st = self.status.lock().unwrap();
        st.scene = scene.to_string();
        self.bus.emit(json!({ "type": "scene", "scene": scene }));
    }

    pub fn stop(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(WorkerCmd::Stop);
        }
        if let Ok(mut guard) = self.pcm_sink.lock() {
            *guard = None;
        }
        // Cleanly join old worker so rapid restarts never leave competing TinyASR/Sherpa threads burning CPU
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
        let mut st = self.status.lock().unwrap();
        st.state = "idle".to_string();
        st.vad_state = "listening".to_string();
        self.bus.emit(json!({ "type": "interim", "text": "" }));
        self.bus.emit(json!({ "type": "status", "state": "stopped", "vadState": "listening" }));
    }

    pub fn start(
        &mut self,
        req: StartSttRequest,
        cfg: &DaemonConfig,
        on_segment: Arc<dyn Fn(String, bool) + Send + Sync>,
    ) -> Result<(), String> {
        self.stop();

        let model_id = req
            .model
            .unwrap_or_else(|| cfg.active_model.clone())
            .trim()
            .to_string();
        let threads = req.threads.unwrap_or(cfg.threads).clamp(1, 4);
        let strict_en = req.strict_english_guard.unwrap_or(true);
        let input_profile = req.input_profile.unwrap_or_else(|| "room".to_string());
        let language = req.language.unwrap_or_else(|| cfg.language.clone());
        let use_mic = req.use_mic.unwrap_or(false);

        let (pcm_tx, pcm_rx): (SyncSender<Vec<f32>>, Receiver<Vec<f32>>) = mpsc::sync_channel(96);
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = stop_flag.clone();
        let bus = self.bus.clone();
        let status = self.status.clone();
        let cfg_clone = cfg.clone();

        if use_mic {
            let mic_device = cfg.mic_device.clone();
            let mic_tx = pcm_tx.clone();
            let mic_stop = stop_flag.clone();
            thread::spawn(move || {
                if let Ok(_mic) = start_mic_capture(&mic_device, mic_tx) {
                    while !mic_stop.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            });
        }

        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let tinyasr_cache = self.tinyasr_cache.clone();
        let hw_cores = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);

        let handle = thread::spawn(move || {
            let model_dir = match model_dir_for(&model_id) {
                Some(d) => d,
                None => {
                    let _ = ready_tx.send(Err(format!("Unsupported local Rust model: {model_id}")));
                    return;
                }
            };

            let mut tinyasr_models_box: Option<&'static tinyasr::Models> = None;
            let mut backend = match model_id.as_str() {
                "tinyasr-en" | "tinyasr-spark-en" => {
                    let target_dir = if model_id == "tinyasr-spark-en" {
                        model_dir.to_string_lossy().to_string()
                    } else {
                        cfg_clone.model_dir.clone()
                    };
                    let cached = {
                        let guard = tinyasr_cache.lock().unwrap();
                        guard
                            .as_ref()
                            .filter(|c| c.0 == target_dir)
                            .map(|c| c.1)
                    };
                    let loaded_res = match cached {
                        Some(m) => Ok(m),
                        None => load_tinyasr_models(&target_dir, hw_cores.clamp(2, 3)).map(|m| {
                            let leaked: &'static tinyasr::Models = Box::leak(Box::new(m));
                            *tinyasr_cache.lock().unwrap() =
                                Some(CachedTinyAsrModels(target_dir.clone(), leaked));
                            leaked
                        }),
                    };
                    match loaded_res {
                        Ok(leaked) => {
                            tinyasr_models_box = Some(leaked);
                            match open_tinyasr_session(leaked, &cfg_clone) {
                                Ok(s) => ActiveBackend::TinyAsr(s),
                                Err(e) => {
                                    let _ = ready_tx.send(Err(e));
                                    return;
                                }
                            }
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    }
                }
                "peel-listen-1" => match SherpaOfflineEngine::load(&model_dir, "transducer", hw_cores.clamp(2, 3), true) {
                    Ok(e) => ActiveBackend::Sherpa(e),
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                },
                "sherpa-parakeet-v2-en" => match SherpaOfflineEngine::load(&model_dir, "nemo_transducer", hw_cores.clamp(2, 4), false) {
                    Ok(e) => ActiveBackend::Sherpa(e),
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                },
                other => {
                    let _ = ready_tx.send(Err(format!("Model '{other}' is not a native Rust STT engine")));
                    return;
                }
            };

            {
                let mut st = status.lock().unwrap();
                st.state = "listening".to_string();
                st.model = model_id.clone();
                st.vad_state = "listening".to_string();
                st.ewma_rtf = 0.0;
                st.last_error = None;
            }
            bus.emit(json!({ "type": "status", "state": "listening", "model": model_id, "vadState": "listening" }));
            let _ = ready_tx.send(Ok(()));

            let mut segmenter = match model_id.as_str() {
                // Upstream peel_listen.py: 0.78s pre-roll, 0.60s silence, 8.0s max window for fuller sentence accuracy
                "peel-listen-1" => LiveSegmenter::with_timings((8.0 * SAMPLE_RATE as f32) as usize, 26, 20),
                // Parakeet 0.6B: balanced 0.54s pre-roll, 0.48s silence, 7.5s max window (fewer redundant 0.6B encoder passes)
                _ => LiveSegmenter::with_timings((7.5 * SAMPLE_RATE as f32) as usize, 18, 16),
            };
            let mut paused = false;
            let mut hygiene = SessionHygiene::new();
            let mut tinyasr_low_cpu = false;
            let mut queue: VecDeque<crate::audio_pipeline::SegmentedUtterance> = VecDeque::new();
            let mut last_vad = "listening";
            let mut last_partial_at = Instant::now();
            let mut last_partial_samples: usize = 0;
            let mut prev_partial_words: Vec<String> = Vec::new();
            // Cache latest partial so natural silence commits reuse it at 0ms when 0 new speech frames arrived
            let mut partial_cache: Option<(u64, usize, String)> = None;
            let partial_interval = Duration::from_millis(match model_id.as_str() {
                "peel-listen-1" => 480,
                _ => 1150,
            });
            let partial_rtf_cap: f32 = if model_id == "peel-listen-1" { 0.50 } else { 0.35 };

            let emit_vad = |next: &'static str, last: &mut &'static str| {
                if *last != next {
                    *last = next;
                    if let Ok(mut st) = status.lock() {
                        st.vad_state = next.to_string();
                    }
                    bus.emit(json!({ "type": "vad", "vadState": next }));
                }
            };

            while !stop_clone.load(Ordering::Relaxed) {
                while let Ok(cmd) = cmd_rx.try_recv() {
                    match cmd {
                        WorkerCmd::Pause => {
                            paused = true;
                            while pcm_rx.try_recv().is_ok() {}
                            segmenter.reset();
                            queue.clear();
                            last_partial_samples = 0;
                            prev_partial_words.clear();
                            partial_cache = None;
                            if let (ActiveBackend::TinyAsr(ref mut s), Some(m)) = (&mut backend, tinyasr_models_box) {
                                if let Ok(fresh) = open_tinyasr_session(m, &cfg_clone) {
                                    *s = fresh;
                                    tinyasr_low_cpu = false;
                                }
                            }
                            hygiene.reset();
                            emit_vad("listening", &mut last_vad);
                        }
                        WorkerCmd::Resume => {
                            paused = false;
                            segmenter.reset();
                            queue.clear();
                            last_partial_samples = 0;
                            prev_partial_words.clear();
                            partial_cache = None;
                            if let (ActiveBackend::TinyAsr(ref mut s), Some(m)) = (&mut backend, tinyasr_models_box) {
                                if let Ok(fresh) = open_tinyasr_session(m, &cfg_clone) {
                                    *s = fresh;
                                    tinyasr_low_cpu = false;
                                }
                            }
                            hygiene.reset();
                        }
                        WorkerCmd::Flush => {
                            if !paused {
                                if let Some(u) = segmenter.flush() {
                                    queue.push_back(u);
                                }
                            }
                        }
                        WorkerCmd::Stop => {
                            stop_clone.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                if stop_clone.load(Ordering::Relaxed) {
                    break;
                }

                let chunk = match pcm_rx.recv_timeout(Duration::from_millis(60)) {
                    Ok(c) => c,
                    Err(_) => {
                        if !queue.is_empty() {
                            Vec::new()
                        } else {
                            continue;
                        }
                    }
                };
                if paused {
                    continue;
                }

                if let ActiveBackend::TinyAsr(ref mut session) = backend {
                    if !chunk.is_empty() {
                        let mut batch = vec![chunk];
                        while let Ok(next) = pcm_rx.try_recv() {
                            batch.push(next);
                        }
                        // Only shed if backlog truly exceeds ~4s (>64 chunks) — never drop normal 300-600ms re-decode bursts!
                        let total_samples: usize = batch.iter().map(|b| b.len()).sum();
                        if total_samples > SAMPLE_RATE * 4 {
                            // Flush current session cleanly before jumping to newest ~1.5s live head
                            let fin_ev = session.finish();
                            let (fin_lines, _) = extract_text_events(&fin_ev);
                            for line in fin_lines {
                                let clean = filter_hallucinations(&line, strict_en, 1500, false);
                                if !clean.is_empty() {
                                    bus.emit(json!({ "type": "transcript", "text": clean, "utteranceEnd": true, "language": language }));
                                    on_segment(clean, true);
                                }
                            }
                            tinyasr_low_cpu = true;
                            if let Some(m) = tinyasr_models_box {
                                if let Ok(fresh) = open_tinyasr_session_with_mode(m, &cfg_clone, true, 1) {
                                    *session = fresh;
                                    hygiene.reset();
                                }
                            }
                            let mut kept = 0usize;
                            let mut keep_from = batch.len();
                            for i in (0..batch.len()).rev() {
                                kept += batch[i].len();
                                keep_from = i;
                                if kept >= (SAMPLE_RATE * 3) / 2 {
                                    break;
                                }
                            }
                            if keep_from > 0 {
                                batch.drain(..keep_from);
                            }
                        }

                        // Coalesce queued PCM pieces into a single contiguous buffer so TinyASR processes cleanly without per-chunk overhead
                        let combined: Vec<f32> = if batch.len() == 1 {
                            batch.into_iter().next().unwrap()
                        } else {
                            let cap: usize = batch.iter().map(|b| b.len()).sum();
                            let mut merged = Vec::with_capacity(cap);
                            for b in batch {
                                merged.extend_from_slice(&b);
                            }
                            merged
                        };

                        let mut last_had_partial = false;
                        let mut committed_any = false;
                        if !combined.is_empty() {
                            let t0 = Instant::now();
                            let ev = session.push(&combined);
                            let dt = t0.elapsed().as_secs_f32();
                            let audio_s = combined.len() as f32 / SAMPLE_RATE as f32;
                            let mut cur_ewma = 0.0_f32;
                            if audio_s > 0.0 {
                                if let Ok(mut st) = status.lock() {
                                    st.ewma_rtf = 0.85 * st.ewma_rtf + 0.15 * (dt / audio_s);
                                    cur_ewma = st.ewma_rtf;
                                }
                            }
                            let (finals, partial) = extract_text_events(&ev);
                            last_had_partial = partial.is_some();
                            if let Some(p) = partial {
                                hygiene.mark_speech();
                                emit_vad("speaking", &mut last_vad);
                                let clean = filter_hallucinations(&p, strict_en, 500, false);
                                bus.emit(json!({ "type": "interim", "text": clean }));
                            }
                            for line in finals {
                                committed_any = true;
                                hygiene.mark_commit();
                                let clean = filter_hallucinations(&line, strict_en, 1500, false);
                                if !clean.is_empty() {
                                    bus.emit(json!({
                                        "type": "transcript",
                                        "text": clean,
                                        "utteranceEnd": true,
                                        "language": language
                                    }));
                                    on_segment(clean, true);
                                }
                                bus.emit(json!({ "type": "interim", "text": "" }));
                                emit_vad("listening", &mut last_vad);
                            }

                            // Adaptive downgrade to low_cpu + beam 1 only if sustained CPU load pushes RTF > 0.65
                            if !tinyasr_low_cpu && cur_ewma > 0.65 {
                                tinyasr_low_cpu = true;
                            }
                        }

                        // Cleanly cut uninterrupted >45s monologues (tinyasr-web pattern) or recycle after commit/idle
                        let forced_45s = hygiene.should_max_utterance_cut(last_had_partial);
                        let should_recycle = forced_45s
                            || (committed_any && hygiene.should_commit_recycle())
                            || hygiene.should_quiet_recycle(last_had_partial);
                        if should_recycle {
                            if forced_45s {
                                let fin_ev = session.finish();
                                let (fin_lines, _) = extract_text_events(&fin_ev);
                                for line in fin_lines {
                                    let clean = filter_hallucinations(&line, strict_en, 1500, false);
                                    if !clean.is_empty() {
                                        bus.emit(json!({ "type": "transcript", "text": clean, "utteranceEnd": true, "language": language }));
                                        on_segment(clean, true);
                                    }
                                }
                                bus.emit(json!({ "type": "interim", "text": "" }));
                            }
                            if let Some(m) = tinyasr_models_box {
                                let beam = if tinyasr_low_cpu { 1 } else { cfg_clone.beam.clamp(1, 2) };
                                if let Ok(fresh) = open_tinyasr_session_with_mode(m, &cfg_clone, tinyasr_low_cpu, beam) {
                                    *session = fresh;
                                    hygiene.reset();
                                }
                            }
                        }
                    }
                    continue;
                }

                if !chunk.is_empty() {
                    for seg in segmenter.feed(&chunk) {
                        queue.push_back(seg);
                    }
                    // Shed stale backlog so live speech stays real-time
                    while queue.len() > 2 {
                        queue.pop_front();
                    }
                    if segmenter.is_speaking() && queue.is_empty() {
                        emit_vad("speaking", &mut last_vad);
                        let cur_len = segmenter.current_audio().len();
                        let cur_rtf = status.lock().map(|s| s.ewma_rtf).unwrap_or(0.0);
                        // Self-throttled streaming partials for Peel Listen 1 & Parakeet v2
                        if cur_rtf < partial_rtf_cap
                            && last_partial_at.elapsed() >= partial_interval
                            && cur_len >= 8000
                            && cur_len >= last_partial_samples + 6400
                        {
                            last_partial_at = Instant::now();
                            last_partial_samples = cur_len;
                            let live_audio = segmenter.current_audio();
                            let seg_start = segmenter.current_start_sample();
                            let seg_speech_frames = segmenter.speech_frames();
                            let max_win = (6.0 * SAMPLE_RATE as f32) as usize;
                            let truncated = live_audio.len() > max_win;
                            let win = if truncated {
                                &live_audio[live_audio.len() - max_win..]
                            } else {
                                live_audio
                            };
                            let prepared = if input_profile == "soundboard" {
                                win.to_vec()
                            } else {
                                normalize_quiet_audio(win, 0.08, 0.008, 2.2)
                            };
                            let partial_res = match &mut backend {
                                ActiveBackend::Sherpa(eng) => eng.transcribe(&prepared),
                                ActiveBackend::TinyAsr(_) => Ok(String::new()),
                            };
                            if let Ok(raw) = partial_res {
                                if stop_clone.load(Ordering::Relaxed) || paused {
                                    continue;
                                }
                                let clean = filter_hallucinations(&raw, strict_en, segmenter.current_duration_ms(), false);
                                if !clean.is_empty() {
                                    if !truncated {
                                        partial_cache = Some((seg_start, seg_speech_frames, clean.clone()));
                                    }
                                    let words: Vec<String> = clean.split_whitespace().map(str::to_string).collect();
                                    let mut shared = 0usize;
                                    for (a, b) in prev_partial_words.iter().zip(words.iter()) {
                                        if a.eq_ignore_ascii_case(b) {
                                            shared += 1;
                                        } else {
                                            break;
                                        }
                                    }
                                    let locked_prefix = words[..shared].join(" ");
                                    prev_partial_words = words;
                                    bus.emit(json!({
                                        "type": "interim",
                                        "text": clean,
                                        "lockedPrefix": locked_prefix
                                    }));
                                    on_segment(clean, false);
                                }
                            }
                            drop(prepared);
                        }
                    }
                }

                if let Some(job) = queue.pop_front() {
                    last_partial_samples = 0;
                    prev_partial_words.clear();
                    let dur_ms = (job.audio.len() as u64 * 1000) / SAMPLE_RATE as u64;
                    if dur_ms < 240 {
                        partial_cache = None;
                        continue;
                    }
                    // Reuse latest full-utterance partial at 0ms cost when natural silence added 0 new speech frames
                    let cached_text = if !job.forced {
                        partial_cache
                            .take()
                            .filter(|(s_start, s_frames, _)| {
                                *s_start == job.start_sample && *s_frames == job.speech_frames
                            })
                            .map(|(_, _, t)| t)
                    } else {
                        partial_cache = None;
                        None
                    };
                    let start_ms = (job.start_sample * 1000) / SAMPLE_RATE as u64;
                    let end_ms = (job.end_sample * 1000) / SAMPLE_RATE as u64;
                    let forced = job.forced;
                    let low_rms = job.low_rms;

                    let decoded = if let Some(hit) = cached_text {
                        Ok(hit)
                    } else {
                        emit_vad("processing", &mut last_vad);
                        let prepared = if input_profile == "soundboard" {
                            job.audio
                        } else {
                            normalize_quiet_audio(&job.audio, 0.08, 0.008, 2.2)
                        };
                        let t0 = Instant::now();
                        let res = match &mut backend {
                            ActiveBackend::Sherpa(eng) => eng.transcribe(&prepared),
                            ActiveBackend::TinyAsr(_) => Ok(String::new()),
                        };
                        let dt = t0.elapsed().as_secs_f32();
                        let audio_s = (dur_ms as f32) / 1000.0;
                        if audio_s > 0.0 {
                            if let Ok(mut st) = status.lock() {
                                st.ewma_rtf = 0.75 * st.ewma_rtf + 0.25 * (dt / audio_s);
                            }
                        }
                        // Flush decoded audio buffers immediately after inference so RAM stays flat across multi-hour sermons
                        drop(prepared);
                        res
                    };
                    if stop_clone.load(Ordering::Relaxed) || paused {
                        continue;
                    }
                    match decoded {
                        Ok(raw) => {
                            let clean = filter_hallucinations(&raw, strict_en, dur_ms, low_rms);
                            if !clean.is_empty() {
                                bus.emit(json!({
                                    "type": "transcript",
                                    "text": clean,
                                    "startMs": start_ms,
                                    "endMs": end_ms,
                                    "utteranceEnd": !forced,
                                    "lowRms": low_rms,
                                    "language": language
                                }));
                                on_segment(clean, !forced);
                            }
                        }
                        Err(e) => {
                            bus.emit(json!({ "type": "error", "message": e }));
                        }
                    }
                    bus.emit(json!({ "type": "interim", "text": "" }));
                    emit_vad("listening", &mut last_vad);
                }
            }

            if let Ok(mut st) = status.lock() {
                st.state = "idle".to_string();
                st.vad_state = "listening".to_string();
            }
        });

        match ready_rx.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(())) => {
                if let Ok(mut guard) = self.pcm_sink.lock() {
                    *guard = Some(pcm_tx);
                }
                self.cmd_tx = Some(cmd_tx);
                self.stop_flag = Some(stop_flag);
                self.worker_handle = Some(handle);
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = handle.join();
                let mut st = self.status.lock().unwrap();
                st.state = "error".to_string();
                st.last_error = Some(e.clone());
                Err(e)
            }
            Err(_) => {
                stop_flag.store(true, Ordering::Relaxed);
                let _ = cmd_tx.send(WorkerCmd::Stop);
                Err("STT worker startup timed out".to_string())
            }
        }
    }
}

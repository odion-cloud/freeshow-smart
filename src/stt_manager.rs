//! Unified native Rust STT Manager replacing Electron's TS SpeechToTextManager,
//! SherpaTranscriber/sherpaWorker, TinyAsrTranscriber/tinyasrWorker, and KirinkiTranscriber.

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
use crate::miskal_engine::MiskalEngine;
use crate::models::model_dir_for;
use crate::ort_models::KirinkiEngine;
use crate::sherpa_ffi::SherpaOfflineEngine;
use crate::stt::{extract_text_events, load_tinyasr_models, open_tinyasr_session, SessionHygiene};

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
    Kirinki(KirinkiEngine),
    Miskal(MiskalEngine),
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

        let (pcm_tx, pcm_rx): (SyncSender<Vec<f32>>, Receiver<Vec<f32>>) = mpsc::sync_channel(48);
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

        thread::spawn(move || {
            let model_dir = match model_dir_for(&model_id) {
                Some(d) => d,
                None => {
                    let _ = ready_tx.send(Err(format!("Unsupported local Rust model: {model_id}")));
                    return;
                }
            };

            let mut tinyasr_models_box: Option<&'static tinyasr::Models> = None;
            let mut backend = match model_id.as_str() {
                "tinyasr-en" => {
                    let cached = {
                        let guard = tinyasr_cache.lock().unwrap();
                        guard
                            .as_ref()
                            .filter(|c| c.0 == cfg_clone.model_dir)
                            .map(|c| c.1)
                    };
                    let loaded_res = match cached {
                        Some(m) => Ok(m),
                        None => load_tinyasr_models(&cfg_clone.model_dir, threads).map(|m| {
                            let leaked: &'static tinyasr::Models = Box::leak(Box::new(m));
                            *tinyasr_cache.lock().unwrap() =
                                Some(CachedTinyAsrModels(cfg_clone.model_dir.clone(), leaked));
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
                "peel-listen-1" => match SherpaOfflineEngine::load(&model_dir, "transducer", 2, true) {
                    Ok(e) => ActiveBackend::Sherpa(e),
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                },
                "sherpa-parakeet-v2-en" => match SherpaOfflineEngine::load(&model_dir, "nemo_transducer", threads.min(3), false) {
                    Ok(e) => ActiveBackend::Sherpa(e),
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                },
                "kirinki-110m" => match KirinkiEngine::load(&model_dir, threads) {
                    Ok(e) => ActiveBackend::Kirinki(e),
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                },
                "miskal-en" => match MiskalEngine::load(&model_dir, threads.min(2)) {
                    Ok(e) => ActiveBackend::Miskal(e),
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
                st.last_error = None;
            }
            bus.emit(json!({ "type": "status", "state": "listening", "model": model_id, "vadState": "listening" }));
            let _ = ready_tx.send(Ok(()));

            let max_seg = match model_id.as_str() {
                "peel-listen-1" | "miskal-en" => (5.5 * SAMPLE_RATE as f32) as usize,
                "kirinki-110m" => (5.0 * SAMPLE_RATE as f32) as usize,
                _ => (4.5 * SAMPLE_RATE as f32) as usize,
            };
            let mut segmenter = LiveSegmenter::new(max_seg);
            let mut paused = false;
            let mut hygiene = SessionHygiene::new();
            let mut queue: VecDeque<crate::audio_pipeline::SegmentedUtterance> = VecDeque::new();
            let mut last_vad = "listening";
            let mut last_partial_at = Instant::now();
            let mut last_partial_samples: usize = 0;
            let mut prev_partial_words: Vec<String> = Vec::new();
            let partial_interval = Duration::from_millis(match model_id.as_str() {
                "miskal-en" => 300,
                "peel-listen-1" => 420,
                "kirinki-110m" => 550,
                _ => 700,
            });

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
                            if let (ActiveBackend::TinyAsr(ref mut s), Some(m)) = (&mut backend, tinyasr_models_box) {
                                if let Ok(fresh) = open_tinyasr_session(m, &cfg_clone) {
                                    *s = fresh;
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
                            if let (ActiveBackend::TinyAsr(ref mut s), Some(m)) = (&mut backend, tinyasr_models_box) {
                                if let Ok(fresh) = open_tinyasr_session(m, &cfg_clone) {
                                    *s = fresh;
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
                        // Drain stale backlog keeping only the newest ~0.6s so TinyASR stays locked to live speech
                        let mut batch = vec![chunk];
                        while let Ok(next) = pcm_rx.try_recv() {
                            batch.push(next);
                        }
                        if batch.len() > 6 {
                            let skip = batch.len() - 6;
                            batch.drain(..skip);
                        }

                        let mut last_had_partial = false;
                        let mut committed_any = false;
                        for piece in batch {
                            if piece.is_empty() {
                                continue;
                            }
                            let t0 = Instant::now();
                            let ev = session.push(&piece);
                            let dt = t0.elapsed().as_secs_f32();
                            let audio_s = piece.len() as f32 / SAMPLE_RATE as f32;
                            if audio_s > 0.0 {
                                if let Ok(mut st) = status.lock() {
                                    st.ewma_rtf = 0.85 * st.ewma_rtf + 0.15 * (dt / audio_s);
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
                                hygiene.mark_speech();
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
                        }

                        // Recycle TinyASR session right after commit (~75s) or quiet pause (~60s) to keep RAM & speed flat across hours
                        let should_recycle = (committed_any && hygiene.should_commit_recycle())
                            || hygiene.should_quiet_recycle(last_had_partial);
                        if should_recycle {
                            if let Some(m) = tinyasr_models_box {
                                if let Ok(fresh) = open_tinyasr_session(m, &cfg_clone) {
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
                        // Real-time streaming partials for Peel Listen 1, Kirinki-110M, and Parakeet v2
                        // (self-throttles if EWMA RTF >= 0.55 so live CPU never falls behind!)
                        if cur_rtf < 0.55
                            && last_partial_at.elapsed() >= partial_interval
                            && cur_len >= 7200
                            && cur_len >= last_partial_samples + 4800
                        {
                            last_partial_at = Instant::now();
                            last_partial_samples = cur_len;
                            let max_win = (4.5 * SAMPLE_RATE as f32) as usize;
                            let live_audio = segmenter.current_audio();
                            let win = if live_audio.len() > max_win {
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
                                ActiveBackend::Kirinki(eng) => eng.transcribe(&prepared),
                                ActiveBackend::Miskal(eng) => eng.transcribe_partial(&prepared),
                                ActiveBackend::TinyAsr(_) => Ok(String::new()),
                            };
                            if let Ok(raw) = partial_res {
                                if stop_clone.load(Ordering::Relaxed) || paused {
                                    continue;
                                }
                                let clean = filter_hallucinations(&raw, strict_en, segmenter.current_duration_ms(), false);
                                if !clean.is_empty() {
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
                        continue;
                    }
                    emit_vad("processing", &mut last_vad);
                    let prepared = if input_profile == "soundboard" {
                        job.audio
                    } else {
                        normalize_quiet_audio(&job.audio, 0.08, 0.008, 2.2)
                    };
                    let cur_rtf_for_final = status.lock().map(|s| s.ewma_rtf).unwrap_or(0.0);
                    let t0 = Instant::now();
                    let decoded = match &mut backend {
                        ActiveBackend::Sherpa(eng) => eng.transcribe(&prepared),
                        ActiveBackend::Kirinki(eng) => eng.transcribe(&prepared),
                        ActiveBackend::Miskal(eng) => eng.transcribe_final(&prepared, cur_rtf_for_final > 0.25),
                        ActiveBackend::TinyAsr(_) => Ok(String::new()),
                    };
                    let dt = t0.elapsed().as_secs_f32();
                    let audio_s = (dur_ms as f32) / 1000.0;
                    if audio_s > 0.0 {
                        if let Ok(mut st) = status.lock() {
                            st.ewma_rtf = 0.75 * st.ewma_rtf + 0.25 * (dt / audio_s);
                        }
                    }
                    let start_ms = (job.start_sample * 1000) / SAMPLE_RATE as u64;
                    let end_ms = (job.end_sample * 1000) / SAMPLE_RATE as u64;
                    let forced = job.forced;
                    let low_rms = job.low_rms;
                    // Flush decoded audio buffers immediately after inference so RAM stays flat across multi-hour sermons
                    drop(prepared);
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
                Ok(())
            }
            Ok(Err(e)) => {
                let mut st = self.status.lock().unwrap();
                st.state = "error".to_string();
                st.last_error = Some(e.clone());
                Err(e)
            }
            Err(_) => Err("STT worker startup timed out".to_string()),
        }
    }
}

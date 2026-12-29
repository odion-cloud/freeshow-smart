//! Headless native Rust HTTP + threaded SSE backend for FreeShow Smart.
//! No custom HTML/JS UI — FreeShow renders its native Svelte Smart tab panels.

use serde::Serialize;
use serde_json::json;
use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Response, Server};

use crate::audio::list_input_devices;
use crate::audio_pipeline::int16_le_to_f32;
use crate::bible::{BibleIndex, DetectedScripture, ScriptureAction, ScriptureEngine};
use crate::config::DaemonConfig;
use crate::freeshow_api::FreeShowClient;
use crate::models::{is_valid_model_id, scan_models};
use crate::stt::TranscriptLog;
use crate::stt_manager::{StartSttRequest, SttManager};

#[derive(Debug, Clone, Serialize)]
pub struct StatusSnapshot {
    pub state: String,
    pub model: String,
    pub vad_state: String,
    pub scene: String,
    pub bible_name: String,
    pub threads: usize,
    pub freeshow_connected: bool,
    pub total_words: usize,
    pub ewma_rtf: f32,
    pub rss_mb: f32,
    pub finalized: String,
    pub detections: Vec<DetectedScripture>,
    pub last_error: Option<String>,
}

pub struct SharedState {
    pub config: DaemonConfig,
    pub bible: BibleIndex,
    pub log: TranscriptLog,
    pub scripture_engine: ScriptureEngine,
    pub detections: VecDeque<DetectedScripture>,
    pub freeshow_connected: bool,
    pub stt: SttManager,
}

#[cfg(windows)]
pub fn current_rss_mb() -> f32 {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(proc_h: isize, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
    }
    unsafe {
        let mut pmc = std::mem::zeroed::<ProcessMemoryCounters>();
        pmc.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) != 0 {
            return pmc.working_set_size as f32 / (1024.0 * 1024.0);
        }
    }
    0.0
}

#[cfg(not(windows))]
pub fn current_rss_mb() -> f32 {
    0.0
}

fn load_active_bible(cfg: &DaemonConfig) -> BibleIndex {
    let p = Path::new(&cfg.bibles_dir).join(&cfg.bible_file);
    BibleIndex::load_fsb(&p).unwrap_or_else(|e| {
        eprintln!("[Bible] Fallback to built-in bounds ({e})");
        BibleIndex::fallback_basic()
    })
}

fn json_resp(code: u16, body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    let hdr = Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap();
    let cors = Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap();
    Response::from_string(body)
        .with_status_code(code)
        .with_header(hdr)
        .with_header(cors)
}

struct SseReader {
    rx: std::sync::mpsc::Receiver<String>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for SseReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos < self.buf.len() {
            let n = (self.buf.len() - self.pos).min(out.len());
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        match self.rx.recv_timeout(Duration::from_secs(10)) {
            Ok(msg) => {
                self.buf = msg.into_bytes();
                self.pos = 0;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                self.buf = b": ping\n\n".to_vec();
                self.pos = 0;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
        }
        let n = self.buf.len().min(out.len());
        out[..n].copy_from_slice(&self.buf[..n]);
        self.pos = n;
        Ok(n)
    }
}

pub fn run_server(cfg: DaemonConfig) -> Result<(), String> {
    let addr = format!("127.0.0.1:{}", cfg.daemon_port);
    let server = Server::http(&addr).map_err(|e| format!("Failed to bind {addr}: {e}"))?;
    let bible = load_active_bible(&cfg);
    let log = TranscriptLog::new(&cfg.notes_dir, cfg.transcript_ram_words);
    let scripture_engine = ScriptureEngine::new(cfg.cooldown_sec);
    let init_connected = FreeShowClient::new(cfg.freeshow_rest_url.clone(), cfg.freeshow_auth_key.clone()).ping();
    let stt = SttManager::new(&cfg.active_model);
    let event_bus = stt.bus.clone();

    let shared = Arc::new(Mutex::new(SharedState {
        config: cfg.clone(),
        bible,
        log,
        scripture_engine,
        detections: VecDeque::new(),
        freeshow_connected: init_connected,
        stt,
    }));

    // Background heartbeat probing FreeShow REST API every 5s
    let hb_shared = shared.clone();
    thread::spawn(move || loop {
        thread::sleep(Duration::from_secs(5));
        let (url, key) = {
            let st = hb_shared.lock().unwrap();
            (st.config.freeshow_rest_url.clone(), st.config.freeshow_auth_key.clone())
        };
        let ok = FreeShowClient::new(url, key).ping();
        if let Ok(mut st) = hb_shared.lock() {
            st.freeshow_connected = ok;
        }
    });

    println!("FreeShow Smart headless backend v{} listening at http://{addr}", env!("CARGO_PKG_VERSION"));

    for mut req in server.incoming_requests() {
        let method = req.method().clone();
        let url_path = req.url().split('?').next().unwrap_or("/").to_string();

        // Spawn a dedicated thread for long-lived SSE streams so /stt/audio never blocks!
        if method == Method::Get && url_path == "/events" {
            let rx = event_bus.subscribe();
            let bus_init = json!({ "type": "hello", "version": env!("CARGO_PKG_VERSION") });
            let reader = SseReader {
                rx,
                buf: format!("data: {bus_init}\n\n").into_bytes(),
                pos: 0,
            };
            thread::spawn(move || {
                let ct = Header::from_bytes("Content-Type", "text/event-stream; charset=utf-8").unwrap();
                let cc = Header::from_bytes("Cache-Control", "no-cache").unwrap();
                let cors = Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap();
                let resp = Response::new(
                    tiny_http::StatusCode(200),
                    vec![ct, cc, cors],
                    reader,
                    None,
                    None,
                );
                let _ = req.respond(resp);
            });
            continue;
        }

        // Fast binary path for raw PCM16 16kHz mono audio push from FreeShow
        if method == Method::Post && url_path == "/stt/audio" {
            let mut raw = Vec::with_capacity(4096);
            let _ = req.as_reader().read_to_end(&mut raw);
            if !raw.is_empty() {
                let samples = int16_le_to_f32(&raw);
                if let Ok(st) = shared.lock() {
                    st.stt.push_audio(samples);
                }
            }
            let _ = req.respond(json_resp(200, r#"{"ok":true}"#.to_string()));
            continue;
        }

        let mut body_str = String::new();
        if method == Method::Post {
            let _ = req.as_reader().read_to_string(&mut body_str);
        }

        let resp = match (method, url_path.as_str()) {
            (Method::Get, "/health") => {
                let st = shared.lock().unwrap();
                let ss = st.stt.snapshot();
                json_resp(
                    200,
                    json!({
                        "ok": true,
                        "module": "freeshow-smart",
                        "version": env!("CARGO_PKG_VERSION"),
                        "engine": ss.model,
                        "state": ss.state,
                        "rss_mb": current_rss_mb()
                    })
                    .to_string(),
                )
            }
            (Method::Get, "/status") => {
                let st = shared.lock().unwrap();
                let ss = st.stt.snapshot();
                let snap = StatusSnapshot {
                    state: ss.state,
                    model: ss.model,
                    vad_state: ss.vad_state,
                    scene: ss.scene,
                    bible_name: st.bible.name.clone(),
                    threads: st.config.threads,
                    freeshow_connected: st.freeshow_connected,
                    total_words: st.log.total_words,
                    ewma_rtf: ss.ewma_rtf,
                    rss_mb: current_rss_mb(),
                    finalized: st.log.finalized_text(),
                    detections: st.detections.iter().cloned().collect(),
                    last_error: ss.last_error,
                };
                json_resp(200, serde_json::to_string(&snap).unwrap())
            }
            (Method::Get, "/models") => {
                let active_model = shared.lock().unwrap().config.active_model.clone();
                let list = scan_models(&active_model);
                let installed_count = list.iter().filter(|m| m.installed).count();
                json_resp(200, json!({ "models": list, "installed_count": installed_count }).to_string())
            }
            (Method::Post, "/stt/start") | (Method::Post, "/start") => {
                let start_req: StartSttRequest = serde_json::from_str(&body_str).unwrap_or_default();
                let cb_shared = shared.clone();
                let on_seg = Arc::new(move |text: String, is_final: bool| {
                    let mut st = cb_shared.lock().unwrap();
                    st.log.push_final(&text);
                    let bible = st.bible.clone();
                    let act = st.scripture_engine.process_text(&text, is_final, &bible);
                    if let Some(ScriptureAction::Present(d)) = act {
                        st.detections.push_front(d);
                        while st.detections.len() > 25 {
                            st.detections.pop_back();
                        }
                    }
                });
                let cfg_snap = shared.lock().unwrap().config.clone();
                let mut st = shared.lock().unwrap();
                match st.stt.start(start_req, &cfg_snap, on_seg) {
                    Ok(()) => json_resp(200, r#"{"ok":true}"#.to_string()),
                    Err(e) => json_resp(500, json!({ "ok": false, "error": e }).to_string()),
                }
            }
            (Method::Post, "/stt/pause") | (Method::Post, "/pause") => {
                shared.lock().unwrap().stt.pause();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/stt/resume") | (Method::Post, "/resume") => {
                shared.lock().unwrap().stt.resume();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/stt/flush") => {
                shared.lock().unwrap().stt.flush();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/stt/stop") | (Method::Post, "/stop") => {
                shared.lock().unwrap().stt.stop();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/stt/scene") => {
                let parsed: serde_json::Value = serde_json::from_str(&body_str).unwrap_or_default();
                let scene = parsed.get("scene").and_then(|x| x.as_str()).unwrap_or("speech");
                shared.lock().unwrap().stt.set_scene(scene);
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/clear") => {
                let mut st = shared.lock().unwrap();
                st.log.clear();
                st.detections.clear();
                st.scripture_engine.reset();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Get, "/config") => {
                let st = shared.lock().unwrap();
                json_resp(200, serde_json::to_string(&st.config).unwrap())
            }
            (Method::Post, "/config") => match serde_json::from_str::<serde_json::Value>(&body_str) {
                Ok(patch) => {
                    let mut st = shared.lock().unwrap();
                    if let Some(v) = patch.get("active_model").and_then(|x| x.as_str()) {
                        if is_valid_model_id(v) {
                            st.config.active_model = v.to_string();
                        }
                    }
                    if let Some(v) = patch.get("voice_isolation").and_then(|x| x.as_bool()) {
                        st.config.voice_isolation = v;
                    }
                    if let Some(v) = patch.get("bible_file").and_then(|x| x.as_str()) {
                        st.config.bible_file = v.to_string();
                        st.bible = load_active_bible(&st.config);
                    }
                    if let Some(v) = patch.get("mic_device").and_then(|x| x.as_str()) {
                        st.config.mic_device = v.to_string();
                    }
                    if let Some(v) = patch.get("freeshow_rest_url").and_then(|x| x.as_str()) {
                        st.config.freeshow_rest_url = v.to_string();
                    }
                    if let Some(v) = patch.get("freeshow_auth_key").and_then(|x| x.as_str()) {
                        st.config.freeshow_auth_key = v.to_string();
                    }
                    if let Some(v) = patch.get("threads").and_then(|x| x.as_u64()) {
                        st.config.threads = v as usize;
                    }
                    if let Some(v) = patch.get("auto_present").and_then(|x| x.as_bool()) {
                        st.config.auto_present = v;
                    }
                    st.config.sanitize();
                    let _ = st.config.save();
                    json_resp(200, json!({ "ok": true, "config": st.config }).to_string())
                }
                Err(e) => json_resp(400, json!({ "ok": false, "error": e.to_string() }).to_string()),
            },
            (Method::Get, "/devices") => json_resp(200, json!({ "devices": list_input_devices() }).to_string()),
            (Method::Get, "/bibles") => {
                let dir = shared.lock().unwrap().config.bibles_dir.clone();
                json_resp(200, json!({ "files": BibleIndex::list_fsb_files(&dir) }).to_string())
            }
            (Method::Post, "/project") => {
                let (url, key, bible_id) = {
                    let st = shared.lock().unwrap();
                    (
                        st.config.freeshow_rest_url.clone(),
                        st.config.freeshow_auth_key.clone(),
                        st.config.freeshow_bible_id.clone(),
                    )
                };
                let client = FreeShowClient::new(url, key);
                let parsed: serde_json::Value = serde_json::from_str(&body_str).unwrap_or_default();
                let res = if parsed.get("clear").and_then(|x| x.as_bool()).unwrap_or(false) {
                    client.clear_slide()
                } else if let Some(r) = parsed.get("reference").and_then(|x| x.as_str()) {
                    client.start_scripture(r, if bible_id.is_empty() { None } else { Some(&bible_id) })
                } else {
                    Err("Missing reference".to_string())
                };
                match res {
                    Ok(()) => json_resp(200, r#"{"ok":true}"#.to_string()),
                    Err(e) => json_resp(502, json!({ "ok": false, "error": e }).to_string()),
                }
            }
            _ => json_resp(404, json!({ "error": "Not found" }).to_string()),
        };

        let _ = req.respond(resp);
    }

    Ok(())
}

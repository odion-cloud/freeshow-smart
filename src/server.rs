//! Headless native Rust HTTP + threaded SSE backend for FreeShow Smart.
//! No custom HTML/JS UI — FreeShow renders its native Svelte Smart tab panels.

use serde::Serialize;
use serde_json::json;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Response, Server};

use crate::audio::list_input_devices;
use crate::audio_pipeline::int16_le_to_f32;
use crate::bible::{should_auto_present, BibleIndex, DetectedScripture, ScriptureAction, ScriptureEngine};
use crate::brain::{BrainCompleteRequest, BrainManager};
use crate::config::DaemonConfig;
use crate::freeshow_api::FreeShowClient;
use crate::models::{is_valid_model_id, scan_models};
use crate::ort_models::detect_gpu_acceleration;
use crate::stt::TranscriptLog;
use crate::stt_manager::{StartSttRequest, SttManager};
use crate::ws::WsHub;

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
    pub gpu_backend: String,
    pub ws_port: u16,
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
    pub ws: Option<WsHub>,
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

struct _SseUnused;

pub fn run_server(cfg: DaemonConfig) -> Result<(), String> {
    let addr = format!("127.0.0.1:{}", cfg.daemon_port);
    let server = Server::http(&addr).map_err(|e| format!("Failed to bind {addr}: {e}"))?;
    let bible = load_active_bible(&cfg);
    let log = TranscriptLog::new(&cfg.notes_dir, cfg.transcript_ram_words);
    let scripture_engine = ScriptureEngine::new(cfg.cooldown_sec);
    let init_connected = FreeShowClient::new(cfg.freeshow_rest_url.clone(), cfg.freeshow_auth_key.clone()).ping();
    let stt = SttManager::new(&cfg.active_model);
    let audio_sink = stt.audio_sink();
    let event_bus = stt.bus.clone();
    let stt_status = stt.status.clone();
    let stt_mgr = Arc::new(Mutex::new(stt));
    let brain = BrainManager::new();
    let brain_handle = brain.clone();
    let ws = WsHub::start(cfg.ws_port).ok();
    let active_ws_port = ws.as_ref().map(|h| h.port()).unwrap_or(0);

    let shared = Arc::new(Mutex::new(SharedState {
        config: cfg.clone(),
        bible,
        log,
        scripture_engine,
        detections: VecDeque::new(),
        freeshow_connected: init_connected,
        ws,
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

    println!(
        "FreeShow Smart headless backend v{} listening at http://{addr} (ws:{active_ws_port}, gpu:{})",
        env!("CARGO_PKG_VERSION"),
        detect_gpu_acceleration()
    );

    for mut req in server.incoming_requests() {
        let method = req.method().clone();
        let url_path = req.url().split('?').next().unwrap_or("/").to_string();

        // Spawn a dedicated thread writing raw flushed SSE frames so events arrive in 0ms with zero buffering!
        if method == Method::Get && url_path == "/events" {
            let rx = event_bus.subscribe();
            let bus_init = json!({ "type": "hello", "version": env!("CARGO_PKG_VERSION") });
            thread::spawn(move || {
                let mut w = req.into_writer();
                let headers = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream; charset=utf-8\r\n",
                    "Cache-Control: no-cache\r\n",
                    "Connection: close\r\n",
                    "X-Accel-Buffering: no\r\n",
                    "Access-Control-Allow-Origin: *\r\n\r\n"
                );
                if w.write_all(headers.as_bytes()).is_err() {
                    return;
                }
                let hello = format!("data: {bus_init}\n\n");
                if w.write_all(hello.as_bytes()).is_err() || w.flush().is_err() {
                    return;
                }
                loop {
                    match rx.recv_timeout(Duration::from_secs(10)) {
                        Ok(msg) => {
                            if w.write_all(msg.as_bytes()).is_err() || w.flush().is_err() {
                                break;
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if w.write_all(b": ping\n\n").is_err() || w.flush().is_err() {
                                break;
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
            continue;
        }

        // Fast lock-free path for raw PCM16 16kHz mono audio push from FreeShow (never blocked by SharedState or Brain!)
        if method == Method::Post && url_path == "/stt/audio" {
            let mut raw = Vec::with_capacity(4096);
            let _ = req.as_reader().read_to_end(&mut raw);
            if !raw.is_empty() {
                let samples = int16_le_to_f32(&raw);
                if let Ok(guard) = audio_sink.lock() {
                    if let Some(ref tx) = *guard {
                        let _ = tx.try_send(samples);
                    }
                }
            }
            let _ = req.respond(json_resp(200, r#"{"ok":true}"#.to_string()));
            continue;
        }

        let mut body_str = String::new();
        if method == Method::Post {
            let _ = req.as_reader().read_to_string(&mut body_str);
        }

        // Dispatch potentially blocking/slow routes onto dedicated worker threads so /stt/audio and /health always respond in <1ms!
        if matches!(
            (&method, url_path.as_str()),
            (Method::Get, "/brain/status")
                | (Method::Post, "/brain/stop")
                | (Method::Post, "/brain/complete")
                | (Method::Post, "/mcp/call")
                | (Method::Post, "/project")
                | (Method::Post, "/stt/start")
                | (Method::Post, "/start")
                | (Method::Post, "/stt/stop")
                | (Method::Post, "/stop")
                | (Method::Get, "/devices")
        ) {
            let shared_t = shared.clone();
            let stt_t = stt_mgr.clone();
            let stt_status_t = stt_status.clone();
            let bus_t = event_bus.clone();
            let brain_t = brain_handle.clone();
            thread::spawn(move || {
                let resp = match (method, url_path.as_str()) {
                    (Method::Get, "/brain/status") => {
                        json_resp(200, serde_json::to_string(&brain_t.status()).unwrap())
                    }
                    (Method::Post, "/brain/stop") => {
                        brain_t.stop();
                        json_resp(200, r#"{"ok":true}"#.to_string())
                    }
                    (Method::Post, "/brain/complete") => {
                        match serde_json::from_str::<BrainCompleteRequest>(&body_str) {
                            Ok(breq) => match brain_t.complete(breq) {
                                Ok((text, model, gpu_layers)) => json_resp(
                                    200,
                                    json!({ "ok": true, "text": text, "model": model, "gpuLayers": gpu_layers }).to_string(),
                                ),
                                Err(e) => json_resp(503, json!({ "ok": false, "error": e }).to_string()),
                            },
                            Err(e) => json_resp(400, json!({ "ok": false, "error": e.to_string() }).to_string()),
                        }
                    }
                    (Method::Get, "/devices") => {
                        json_resp(200, json!({ "devices": list_input_devices() }).to_string())
                    }
                    (Method::Post, "/project") => {
                        let (url, key, bible_id) = {
                            let st = shared_t.lock().unwrap();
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
                    (Method::Post, "/mcp/call") => {
                        let parsed: serde_json::Value = serde_json::from_str(&body_str).unwrap_or_default();
                        let name = parsed.get("name").and_then(|x| x.as_str()).unwrap_or("");
                        let args = parsed.get("arguments").cloned().unwrap_or_else(|| json!({}));
                        match name {
                            "status" => {
                                let ss = stt_status_t.lock().unwrap().clone();
                                let st = shared_t.lock().unwrap();
                                json_resp(200, json!({ "ok": true, "result": { "state": ss.state, "model": ss.model, "bible": st.bible.name, "rss_mb": current_rss_mb(), "freeshow_connected": st.freeshow_connected } }).to_string())
                            }
                            "detect_scripture" => {
                                let text = args.get("text").and_then(|x| x.as_str()).unwrap_or("");
                                let is_final = args.get("isFinal").and_then(|x| x.as_bool()).unwrap_or(true);
                                let mut st = shared_t.lock().unwrap();
                                let bible = st.bible.clone();
                                let mode = st.config.auto_present_mode.clone();
                                match st.scripture_engine.process_text(text, is_final, &bible) {
                                    Some(ScriptureAction::Present(d)) => json_resp(200, json!({ "ok": true, "result": { "detected": d, "autoPresent": should_auto_present(d.confidence, &mode) } }).to_string()),
                                    Some(ScriptureAction::ClearSlide) => json_resp(200, r#"{"ok":true,"result":{"action":"clear"}}"#.to_string()),
                                    None => json_resp(200, r#"{"ok":true,"result":{"detected":null}}"#.to_string()),
                                }
                            }
                            "project_scripture" => {
                                let r = args.get("reference").and_then(|x| x.as_str()).unwrap_or("");
                                if r.is_empty() {
                                    json_resp(400, json!({ "ok": false, "error": "Missing reference" }).to_string())
                                } else {
                                    let (url, key, bible_id) = {
                                        let st = shared_t.lock().unwrap();
                                        (st.config.freeshow_rest_url.clone(), st.config.freeshow_auth_key.clone(), st.config.freeshow_bible_id.clone())
                                    };
                                    let client = FreeShowClient::new(url, key);
                                    match client.start_scripture(r, if bible_id.is_empty() { None } else { Some(&bible_id) }) {
                                        Ok(()) => json_resp(200, json!({ "ok": true, "result": { "projected": r } }).to_string()),
                                        Err(e) => json_resp(502, json!({ "ok": false, "error": e }).to_string()),
                                    }
                                }
                            }
                            "clear_slide" => {
                                let (url, key) = {
                                    let st = shared_t.lock().unwrap();
                                    (st.config.freeshow_rest_url.clone(), st.config.freeshow_auth_key.clone())
                                };
                                match FreeShowClient::new(url, key).clear_slide() {
                                    Ok(()) => json_resp(200, json!({ "ok": true, "result": { "cleared": true } }).to_string()),
                                    Err(e) => json_resp(502, json!({ "ok": false, "error": e }).to_string()),
                                }
                            }
                            "brain_complete" => {
                                match serde_json::from_value::<BrainCompleteRequest>(args) {
                                    Ok(breq) => match brain_t.complete(breq) {
                                        Ok((text, model, gpu_layers)) => json_resp(200, json!({ "ok": true, "result": { "text": text, "model": model, "gpuLayers": gpu_layers } }).to_string()),
                                        Err(e) => json_resp(503, json!({ "ok": false, "error": e }).to_string()),
                                    },
                                    Err(e) => json_resp(400, json!({ "ok": false, "error": e.to_string() }).to_string()),
                                }
                            }
                            _ => json_resp(404, json!({ "ok": false, "error": format!("Unknown MCP tool: {name}") }).to_string()),
                        }
                    }
                    (Method::Post, "/stt/start") | (Method::Post, "/start") => {
                        let start_req: StartSttRequest = serde_json::from_str(&body_str).unwrap_or_default();
                        let write_disk = start_req.use_mic.unwrap_or(false);
                        let cfg_snap = {
                            let mut st = shared_t.lock().unwrap();
                            st.log.set_write_disk(write_disk);
                            let mut changed = false;
                            if let Some(ref mode) = start_req.auto_present_mode {
                                if matches!(mode.as_str(), "ask" | "highest" | "high" | "medium") {
                                    st.config.auto_present_mode = mode.clone();
                                    changed = true;
                                }
                            }
                            if let Some(ref bf) = start_req.bible_file {
                                if !bf.trim().is_empty() && st.config.bible_file != *bf {
                                    st.config.bible_file = bf.clone();
                                    st.bible = load_active_bible(&st.config);
                                    changed = true;
                                }
                            }
                            if changed {
                                let _ = st.config.save();
                            }
                            st.config.clone()
                        };
                        let cb_shared = shared_t.clone();
                        let cb_bus = bus_t.clone();
                        let on_seg = Arc::new(move |text: String, is_final: bool| {
                            let mut st = cb_shared.lock().unwrap();
                            if is_final {
                                st.log.push_final(&text);
                            }
                            if let Some(ref ws) = st.ws {
                                ws.broadcast("stt_transcript", json!({ "text": text, "isFinal": is_final }));
                            }
                            let bible = st.bible.clone();
                            let mode = st.config.auto_present_mode.clone();
                            let act = st.scripture_engine.process_text(&text, is_final, &bible);
                            if let Some(ScriptureAction::Present(d)) = act {
                                let auto_present = st.config.auto_present && should_auto_present(d.confidence, &mode);
                                let ev = json!({
                                    "type": "scripture",
                                    "reference": d.reference,
                                    "book": d.book,
                                    "chapter": d.chapter,
                                    "verse": d.verse,
                                    "endVerse": d.end_verse,
                                    "kind": d.kind,
                                    "confidence": d.confidence,
                                    "autoPresent": auto_present,
                                    "verseText": d.verse_text,
                                });
                                cb_bus.emit(ev.clone());
                                if let Some(ref ws) = st.ws {
                                    ws.broadcast("ai_scripture", ev);
                                }
                                st.detections.push_front(d);
                                while st.detections.len() > 25 {
                                    st.detections.pop_back();
                                }
                            }
                        });
                        // Lock ONLY stt_mgr during model load — SharedState remains 100% unlocked for /health and /status!
                        let mut mgr = stt_t.lock().unwrap();
                        match mgr.start(start_req, &cfg_snap, on_seg) {
                            Ok(()) => json_resp(200, r#"{"ok":true}"#.to_string()),
                            Err(e) => json_resp(500, json!({ "ok": false, "error": e }).to_string()),
                        }
                    }
                    (Method::Post, "/stt/stop") | (Method::Post, "/stop") => {
                        stt_t.lock().unwrap().stop();
                        json_resp(200, r#"{"ok":true}"#.to_string())
                    }
                    _ => json_resp(404, json!({ "error": "Not found" }).to_string()),
                };
                let _ = req.respond(resp);
            });
            continue;
        }

        let resp = match (method, url_path.as_str()) {
            (Method::Get, "/health") => {
                let ss = stt_status.lock().unwrap().clone();
                let st = shared.lock().unwrap();
                json_resp(
                    200,
                    json!({
                        "ok": true,
                        "module": "freeshow-smart",
                        "version": env!("CARGO_PKG_VERSION"),
                        "engine": ss.model,
                        "state": ss.state,
                        "rss_mb": current_rss_mb(),
                        "ws_port": st.ws.as_ref().map(|h| h.port()).unwrap_or(0),
                        "gpu_backend": detect_gpu_acceleration()
                    })
                    .to_string(),
                )
            }
            (Method::Get, "/status") => {
                let ss = stt_status.lock().unwrap().clone();
                let st = shared.lock().unwrap();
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
                    gpu_backend: detect_gpu_acceleration().to_string(),
                    ws_port: st.ws.as_ref().map(|h| h.port()).unwrap_or(0),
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
            (Method::Post, "/stt/pause") | (Method::Post, "/pause") => {
                stt_mgr.lock().unwrap().pause();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/stt/resume") | (Method::Post, "/resume") => {
                stt_mgr.lock().unwrap().resume();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/stt/flush") => {
                stt_mgr.lock().unwrap().flush();
                json_resp(200, r#"{"ok":true}"#.to_string())
            }
            (Method::Post, "/stt/scene") => {
                let parsed: serde_json::Value = serde_json::from_str(&body_str).unwrap_or_default();
                let scene = parsed.get("scene").and_then(|x| x.as_str()).unwrap_or("speech");
                stt_mgr.lock().unwrap().set_scene(scene);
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
            (Method::Post, "/scripture/detect") => {
                let parsed: serde_json::Value = serde_json::from_str(&body_str).unwrap_or_default();
                let text = parsed.get("text").and_then(|x| x.as_str()).unwrap_or("");
                let is_final = parsed.get("isFinal").and_then(|x| x.as_bool()).unwrap_or(true);
                let mut st = shared.lock().unwrap();
                let bible = st.bible.clone();
                let mode = st.config.auto_present_mode.clone();
                match st.scripture_engine.process_text(text, is_final, &bible) {
                    Some(ScriptureAction::Present(d)) => {
                        let auto_present = should_auto_present(d.confidence, &mode);
                        json_resp(200, json!({ "ok": true, "detected": d, "autoPresent": auto_present }).to_string())
                    }
                    Some(ScriptureAction::ClearSlide) => json_resp(200, r#"{"ok":true,"action":"clear"}"#.to_string()),
                    None => json_resp(200, r#"{"ok":true,"detected":null}"#.to_string()),
                }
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
                    if let Some(v) = patch.get("auto_present_mode").and_then(|x| x.as_str()) {
                        st.config.auto_present_mode = v.to_string();
                    }
                    st.config.sanitize();
                    let _ = st.config.save();
                    json_resp(200, json!({ "ok": true, "config": st.config }).to_string())
                }
                Err(e) => json_resp(400, json!({ "ok": false, "error": e.to_string() }).to_string()),
            },
            (Method::Get, "/bibles") => {
                let dir = shared.lock().unwrap().config.bibles_dir.clone();
                json_resp(200, json!({ "files": BibleIndex::list_fsb_files(&dir) }).to_string())
            }
            (Method::Get, "/mcp/tools") => {
                let tools = json!({
                    "tools": [
                        { "name": "status", "description": "Get live FreeShow Smart STT/Bible/Brain/RSS status", "inputSchema": { "type": "object", "properties": {} } },
                        { "name": "detect_scripture", "description": "Parse and BM25-match a Bible reference from spoken text", "inputSchema": { "type": "object", "properties": { "text": { "type": "string" }, "isFinal": { "type": "boolean" } }, "required": ["text"] } },
                        { "name": "project_scripture", "description": "Project a scripture reference immediately via FreeShow REST API", "inputSchema": { "type": "object", "properties": { "reference": { "type": "string" } }, "required": ["reference"] } },
                        { "name": "clear_slide", "description": "Clear the active FreeShow output slide", "inputSchema": { "type": "object", "properties": {} } },
                        { "name": "brain_complete", "description": "Run local LFM2.5-350M/Qwen completion with optional JSON schema", "inputSchema": { "type": "object", "properties": { "prompt": { "type": "string" }, "systemPrompt": { "type": "string" }, "model": { "type": "string" } }, "required": ["prompt"] } }
                    ]
                });
                json_resp(200, tools.to_string())
            }
            _ => json_resp(404, json!({ "error": "Not found" }).to_string()),
        };

        let _ = req.respond(resp);
    }

    Ok(())
}

use serde::Serialize;
use serde_json::json;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Response, Server};

use crate::audio::{list_input_devices, start_mic_capture, AudioInputHandle};
use crate::bible::{BibleIndex, DetectedScripture, ScriptureAction, ScriptureEngine};
use crate::config::DaemonConfig;
use crate::freeshow_api::FreeShowClient;
use crate::models::{is_valid_model_id, scan_models};
use crate::stt::{extract_text_events, load_tinyasr_models, open_tinyasr_session, SessionHygiene, TranscriptLog};

const EMBED_INDEX_HTML: &str = include_str!("../ui/index.html");
const EMBED_STYLES_CSS: &str = include_str!("../ui/styles.css");
const EMBED_APP_JS: &str = include_str!("../ui/app.js");

fn read_ui_asset(filename: &str, embedded: &str) -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("ui").join(filename);
            if let Ok(content) = std::fs::read_to_string(p) {
                return content;
            }
        }
    }
    embedded.to_string()
}

fn asset_resp(content_type: &str, body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    let hdr = Header::from_bytes("Content-Type", content_type).unwrap();
    Response::from_string(body).with_header(hdr)
}

fn percent_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusSnapshot {
    pub state: String,
    pub model: String,
    pub bible_name: String,
    pub threads: usize,
    pub freeshow_connected: bool,
    pub total_words: usize,
    pub ewma_rtf: f32,
    pub rss_mb: f32,
    pub finalized: String,
    pub partial: String,
    pub detections: Vec<DetectedScripture>,
    pub last_error: Option<String>,
}

pub struct SharedState {
    pub config: DaemonConfig,
    pub state: String,
    pub bible: BibleIndex,
    pub log: TranscriptLog,
    pub scripture_engine: ScriptureEngine,
    pub detections: VecDeque<DetectedScripture>,
    pub ewma_rtf: f32,
    pub freeshow_connected: bool,
    pub last_error: Option<String>,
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

enum WorkerCtrl {
    Pause,
    Resume,
    Stop,
}

struct RunningPipeline {
    ctrl_tx: mpsc::Sender<WorkerCtrl>,
    _audio: AudioInputHandle,
    stop_flag: Arc<AtomicBool>,
}

fn start_pipeline(shared: Arc<Mutex<SharedState>>) -> Result<RunningPipeline, String> {
    let cfg = shared.lock().unwrap().config.clone();
    let models = load_tinyasr_models(&cfg.model_dir, cfg.threads)?;
    let (pcm_tx, pcm_rx): (mpsc::SyncSender<Vec<f32>>, Receiver<Vec<f32>>) = mpsc::sync_channel(20);
    let audio = start_mic_capture(&cfg.mic_device, pcm_tx)?;
    let (ctrl_tx, ctrl_rx) = mpsc::channel::<WorkerCtrl>();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = stop_flag.clone();
    let fs_client = FreeShowClient::new(cfg.freeshow_rest_url.clone(), cfg.freeshow_auth_key.clone());

    {
        let mut st = shared.lock().unwrap();
        st.state = "listening".to_string();
        st.last_error = None;
    }

    thread::spawn(move || {
        let mut session = match open_tinyasr_session(&models, &cfg) {
            Ok(s) => s,
            Err(e) => {
                let mut st = shared.lock().unwrap();
                st.state = "error".to_string();
                st.last_error = Some(e);
                return;
            }
        };
        let mut paused = false;
        let mut hygiene = SessionHygiene::new();

        while !stop_clone.load(Ordering::Relaxed) {
            while let Ok(ctrl) = ctrl_rx.try_recv() {
                match ctrl {
                    WorkerCtrl::Pause => {
                        paused = true;
                        let mut st = shared.lock().unwrap();
                        st.state = "paused".to_string();
                        st.log.partial.clear();
                    }
                    WorkerCtrl::Resume => {
                        paused = false;
                        if let Ok(fresh) = open_tinyasr_session(&models, &cfg) {
                            session = fresh;
                        }
                        hygiene.reset();
                        let mut st = shared.lock().unwrap();
                        st.state = "listening".to_string();
                    }
                    WorkerCtrl::Stop => {
                        stop_clone.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            }

            let Ok(chunk) = pcm_rx.recv_timeout(Duration::from_millis(80)) else {
                continue;
            };
            if paused {
                continue;
            }

            let t0 = Instant::now();
            let ev = session.push(&chunk);
            let elapsed_s = t0.elapsed().as_secs_f32();
            let audio_s = chunk.len() as f32 / 16_000.0;
            let inst_rtf = if audio_s > 0.0 { elapsed_s / audio_s } else { 0.0 };

            let (finals, partial) = extract_text_events(&ev);
            let mut to_project: Vec<ScriptureAction> = Vec::new();
            let auto_present: bool;
            let bible_id: String;

            {
                let mut st = shared.lock().unwrap();
                st.ewma_rtf = 0.85 * st.ewma_rtf + 0.15 * inst_rtf;
                auto_present = st.config.auto_present;
                bible_id = st.config.freeshow_bible_id.clone();

                if let Some(p) = partial {
                    hygiene.mark_speech();
                    st.log.partial = p.clone();
                    let bible = st.bible.clone();
                    if let Some(act) = st.scripture_engine.process_text(&p, false, &bible) {
                        if let ScriptureAction::Present(ref d) = act {
                            st.detections.push_front(d.clone());
                            while st.detections.len() > 25 {
                                st.detections.pop_back();
                            }
                        }
                        to_project.push(act);
                    }
                }

                for line in finals {
                    hygiene.mark_speech();
                    st.log.push_final(&line);
                    let bible = st.bible.clone();
                    if let Some(act) = st.scripture_engine.process_text(&line, true, &bible) {
                        if let ScriptureAction::Present(ref d) = act {
                            st.detections.push_front(d.clone());
                            while st.detections.len() > 25 {
                                st.detections.pop_back();
                            }
                        }
                        to_project.push(act);
                    }
                }

                if hygiene.should_quiet_recycle(!st.log.partial.is_empty()) {
                    drop(st);
                    if let Ok(fresh) = open_tinyasr_session(&models, &cfg) {
                        session = fresh;
                        hygiene.reset();
                    }
                }
            }

            if auto_present {
                for act in to_project {
                    let res = match act {
                        ScriptureAction::Present(d) => fs_client.start_scripture(
                            &d.reference,
                            if bible_id.is_empty() { None } else { Some(bible_id.as_str()) },
                        ),
                        ScriptureAction::ClearSlide => fs_client.clear_slide(),
                    };
                    if let Ok(mut st) = shared.lock() {
                        st.freeshow_connected = res.is_ok();
                    }
                }
            }
        }

        let _ = session.finish();
        if let Ok(mut st) = shared.lock() {
            st.state = "idle".to_string();
            st.log.partial.clear();
        }
    });

    Ok(RunningPipeline {
        ctrl_tx,
        _audio: audio,
        stop_flag,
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

pub fn run_server(cfg: DaemonConfig) -> Result<(), String> {
    let addr = format!("127.0.0.1:{}", cfg.daemon_port);
    let server = Server::http(&addr).map_err(|e| format!("Failed to bind {addr}: {e}"))?;
    let bible = load_active_bible(&cfg);
    let log = TranscriptLog::new(&cfg.notes_dir, cfg.transcript_ram_words);
    let scripture_engine = ScriptureEngine::new(cfg.cooldown_sec);
    let init_connected = FreeShowClient::new(cfg.freeshow_rest_url.clone(), cfg.freeshow_auth_key.clone()).ping();

    let shared = Arc::new(Mutex::new(SharedState {
        config: cfg.clone(),
        state: "idle".to_string(),
        bible,
        log,
        scripture_engine,
        detections: VecDeque::new(),
        ewma_rtf: 0.0,
        freeshow_connected: init_connected,
        last_error: None,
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

    let mut active: Option<RunningPipeline> = None;
    println!("FreeShow Smart v{} listening at http://{addr}", env!("CARGO_PKG_VERSION"));
    println!("FreeShow REST target: {}", cfg.freeshow_rest_url);

    for mut req in server.incoming_requests() {
        let method = req.method().clone();
        let url_path = req.url().split('?').next().unwrap_or("/").to_string();

        let mut body_str = String::new();
        if method == Method::Post {
            let _ = req.as_reader().read_to_string(&mut body_str);
        }

        let resp = match (method, url_path.as_str()) {
            (Method::Get, "/") => asset_resp("text/html; charset=utf-8", read_ui_asset("index.html", EMBED_INDEX_HTML)),
            (Method::Get, "/styles.css") => asset_resp("text/css; charset=utf-8", read_ui_asset("styles.css", EMBED_STYLES_CSS)),
            (Method::Get, "/app.js") => asset_resp("application/javascript; charset=utf-8", read_ui_asset("app.js", EMBED_APP_JS)),
            (Method::Get, "/health") => {
                let st = shared.lock().unwrap();
                json_resp(
                    200,
                    json!({
                        "ok": true,
                        "module": "freeshow-smart",
                        "version": env!("CARGO_PKG_VERSION"),
                        "engine": st.config.active_model,
                        "state": st.state,
                        "rss_mb": current_rss_mb()
                    })
                    .to_string(),
                )
            }
            (Method::Get, "/models") => {
                let active_model = shared.lock().unwrap().config.active_model.clone();
                let list = scan_models(&active_model);
                let installed_count = list.iter().filter(|m| m.installed).count();
                json_resp(200, json!({ "models": list, "installed_count": installed_count }).to_string())
            }
            (Method::Post, "/models/select") => {
                let parsed: serde_json::Value = serde_json::from_str(&body_str).unwrap_or_default();
                let Some(id) = parsed.get("id").and_then(|x| x.as_str()) else {
                    let _ = req.respond(json_resp(400, json!({ "ok": false, "error": "Missing model id" }).to_string()));
                    continue;
                };
                if !is_valid_model_id(id) {
                    let _ = req.respond(json_resp(400, json!({ "ok": false, "error": "Unsupported model id" }).to_string()));
                    continue;
                }
                let mut st = shared.lock().unwrap();
                st.config.active_model = id.to_string();
                st.config.sanitize();
                let _ = st.config.save();
                json_resp(200, json!({ "ok": true, "active_model": id }).to_string())
            }
            (Method::Get, "/notes") => {
                let dir = shared.lock().unwrap().config.notes_dir.clone();
                let mut files: Vec<serde_json::Value> = Vec::new();
                if let Ok(rd) = std::fs::read_dir(&dir) {
                    for entry in rd.flatten() {
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) == Some("txt") {
                            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                                files.push(json!({ "name": name, "size": size }));
                            }
                        }
                    }
                }
                files.sort_by(|a, b| b["name"].as_str().cmp(&a["name"].as_str()));
                json_resp(200, json!({ "dir": dir, "files": files }).to_string())
            }
            (Method::Get, p) if p.starts_with("/notes/") => {
                let raw_name = &p["/notes/".len()..];
                let name = percent_decode(raw_name);
                if name.contains("..") || name.contains('/') || name.contains('\\') || !name.ends_with(".txt") {
                    json_resp(400, json!({ "ok": false, "error": "Invalid note filename" }).to_string())
                } else {
                    let dir = shared.lock().unwrap().config.notes_dir.clone();
                    let full = Path::new(&dir).join(&name);
                    match std::fs::read_to_string(&full) {
                        Ok(content) => json_resp(200, json!({ "ok": true, "name": name, "content": content }).to_string()),
                        Err(e) => json_resp(404, json!({ "ok": false, "error": e.to_string() }).to_string()),
                    }
                }
            }
            (Method::Get, "/status") => {
                let st = shared.lock().unwrap();
                let snap = StatusSnapshot {
                    state: st.state.clone(),
                    model: st.config.active_model.clone(),
                    bible_name: st.bible.name.clone(),
                    threads: st.config.threads,
                    freeshow_connected: st.freeshow_connected,
                    total_words: st.log.total_words,
                    ewma_rtf: st.ewma_rtf,
                    rss_mb: current_rss_mb(),
                    finalized: st.log.finalized_text(),
                    partial: st.log.partial.clone(),
                    detections: st.detections.iter().cloned().collect(),
                    last_error: st.last_error.clone(),
                };
                json_resp(200, serde_json::to_string(&snap).unwrap())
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
            (Method::Post, "/start") => {
                if let Some(old) = active.take() {
                    old.stop_flag.store(true, Ordering::Relaxed);
                    let _ = old.ctrl_tx.send(WorkerCtrl::Stop);
                }
                match start_pipeline(shared.clone()) {
                    Ok(p) => {
                        active = Some(p);
                        json_resp(200, json!({ "ok": true }).to_string())
                    }
                    Err(e) => {
                        let mut st = shared.lock().unwrap();
                        st.state = "error".to_string();
                        st.last_error = Some(e.clone());
                        json_resp(500, json!({ "ok": false, "error": e }).to_string())
                    }
                }
            }
            (Method::Post, "/pause") => {
                if let Some(ref p) = active {
                    let _ = p.ctrl_tx.send(WorkerCtrl::Pause);
                }
                json_resp(200, json!({ "ok": true }).to_string())
            }
            (Method::Post, "/resume") => {
                if let Some(ref p) = active {
                    let _ = p.ctrl_tx.send(WorkerCtrl::Resume);
                }
                json_resp(200, json!({ "ok": true }).to_string())
            }
            (Method::Post, "/stop") => {
                if let Some(old) = active.take() {
                    old.stop_flag.store(true, Ordering::Relaxed);
                    let _ = old.ctrl_tx.send(WorkerCtrl::Stop);
                }
                shared.lock().unwrap().state = "idle".to_string();
                json_resp(200, json!({ "ok": true }).to_string())
            }
            (Method::Post, "/clear") => {
                let mut st = shared.lock().unwrap();
                st.log.clear();
                st.detections.clear();
                st.scripture_engine.reset();
                json_resp(200, json!({ "ok": true }).to_string())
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
                    Ok(()) => json_resp(200, json!({ "ok": true }).to_string()),
                    Err(e) => json_resp(502, json!({ "ok": false, "error": e }).to_string()),
                }
            }
            _ => json_resp(404, json!({ "error": "Not found" }).to_string()),
        };

        let _ = req.respond(resp);
    }

    Ok(())
}

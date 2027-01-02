//! Native Rust Local Brain runtime manager (`llama-server.exe` / `llama-server`).
//! Automatically selects Vulkan/CUDA/Metal GPU offload when available, falling back cleanly
//! to low-RAM bounded CPU settings (`-c 2048 -np 1 -b 256 -ub 128 -ctk q8_0 -ctv q8_0 -fa on --no-warmup`)
//! plus an automatic background idle reaper that frees 100% of Brain RAM after 2 minutes idle.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::default_bin_dir;

const IDLE_SHUTDOWN: Duration = Duration::from_secs(2 * 60);
const IDLE_REAPER_POLL: Duration = Duration::from_secs(20);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(25);
const DEFAULT_BRAIN_ORDER: &[&str] = &["brain-lfm25-350m", "brain-qwen3-06b", "brain-qwen25-05b"];

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BrainCompleteRequest {
    pub model: Option<String>,
    pub system_prompt: Option<String>,
    pub prompt: String,
    pub json_schema: Option<Value>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrainStatus {
    pub running: bool,
    pub model: String,
    pub port: u16,
    pub gpu_backend: String,
    pub gpu_layers: u32,
    pub runtime_available: bool,
    pub installed_models: Vec<String>,
}

pub fn runtime_dir() -> PathBuf {
    default_bin_dir().join("brain-runtime")
}

pub fn executable_path() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
    let p = runtime_dir().join(exe);
    if p.is_file() && fs::metadata(&p).map(|m| m.len() > 4096).unwrap_or(false) {
        Some(p)
    } else {
        None
    }
}

pub fn detect_brain_gpu_backend() -> &'static str {
    if cfg!(target_os = "macos") {
        return "metal";
    }
    let dir = runtime_dir();
    if dir.join("ggml-cuda.dll").is_file() || dir.join("libggml-cuda.so").is_file() {
        return "cuda";
    }
    if dir.join("ggml-vulkan.dll").is_file() || dir.join("libggml-vulkan.so").is_file() {
        return "vulkan";
    }
    "cpu"
}

pub fn model_gguf_path(model_id: &str) -> PathBuf {
    default_bin_dir().join("stt-models").join(model_id).join("model.gguf")
}

pub fn is_model_ready(model_id: &str) -> bool {
    let p = model_gguf_path(model_id);
    p.is_file() && fs::metadata(&p).map(|m| m.len() >= 50_000_000).unwrap_or(false)
}

pub fn list_installed_models() -> Vec<String> {
    DEFAULT_BRAIN_ORDER
        .iter()
        .filter(|id| is_model_ready(id))
        .map(|s| s.to_string())
        .collect()
}

pub fn resolve_model_id(requested: Option<&str>) -> Option<String> {
    if let Some(req) = requested {
        let trimmed = req.trim();
        if !trimmed.is_empty() && is_model_ready(trimmed) {
            return Some(trimmed.to_string());
        }
    }
    DEFAULT_BRAIN_ORDER
        .iter()
        .find(|id| is_model_ready(id))
        .map(|s| s.to_string())
}

pub fn strip_think_tags(text: &str) -> String {
    let mut out = text.to_string();
    while let Some(start) = out.to_lowercase().find("<think>") {
        if let Some(rel_end) = out[start..].to_lowercase().find("</think>") {
            out.replace_range(start..start + rel_end + 8, "");
        } else {
            out.truncate(start);
            break;
        }
    }
    out.trim().to_string()
}

fn find_free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
        .unwrap_or(18895)
}

struct RunningBrain {
    child: Child,
    port: u16,
    model_id: String,
    model_path: PathBuf,
    gpu_layers: u32,
    last_used: Instant,
}

#[derive(Clone, Default)]
pub struct BrainManager {
    inner: Arc<Mutex<Option<RunningBrain>>>,
    switch_lock: Arc<Mutex<()>>,
}

impl BrainManager {
    pub fn new() -> Self {
        let inner: Arc<Mutex<Option<RunningBrain>>> = Arc::new(Mutex::new(None));
        let reaper_inner = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("brain-idle-reaper".to_string())
            .spawn(move || loop {
                std::thread::sleep(IDLE_REAPER_POLL);
                if let Ok(mut guard) = reaper_inner.lock() {
                    if let Some(rb) = guard.as_mut() {
                        if matches!(rb.child.try_wait(), Ok(Some(_)) | Err(_)) {
                            *guard = None;
                        } else if rb.last_used.elapsed() > IDLE_SHUTDOWN {
                            let _ = rb.child.kill();
                            let _ = rb.child.wait();
                            eprintln!("[Brain] Auto-stopped idle llama-server ({}) to free RAM", rb.model_id);
                            *guard = None;
                        }
                    }
                }
            })
            .ok();

        Self {
            inner,
            switch_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn status(&self) -> BrainStatus {
        let mut guard = self.inner.lock().unwrap();
        if let Some(rb) = guard.as_mut() {
            if matches!(rb.child.try_wait(), Ok(Some(_)) | Err(_)) {
                *guard = None;
            } else if rb.last_used.elapsed() > IDLE_SHUTDOWN {
                let _ = rb.child.kill();
                let _ = rb.child.wait();
                *guard = None;
            }
        }
        let gpu_backend = detect_brain_gpu_backend().to_string();
        let installed_models = list_installed_models();
        let runtime_available = executable_path().is_some();
        match guard.as_ref() {
            Some(rb) => BrainStatus {
                running: true,
                model: rb.model_id.clone(),
                port: rb.port,
                gpu_backend,
                gpu_layers: rb.gpu_layers,
                runtime_available,
                installed_models,
            },
            None => BrainStatus {
                running: false,
                model: installed_models.first().cloned().unwrap_or_default(),
                port: 0,
                gpu_backend,
                gpu_layers: 0,
                runtime_available,
                installed_models,
            },
        }
    }

    pub fn stop(&self) {
        if let Some(mut rb) = self.inner.lock().unwrap().take() {
            let _ = rb.child.kill();
            let _ = rb.child.wait();
        }
    }

    fn spawn_and_wait(exe: &Path, model_id: &str, model_path: &Path, gpu_layers: u32) -> Result<RunningBrain, String> {
        match Self::spawn_and_wait_with_kv(exe, model_id, model_path, gpu_layers, true) {
            Ok(rb) => Ok(rb),
            Err(first_err) => {
                eprintln!("[Brain] Quantized KV startup failed ({first_err}), retrying with default KV cache");
                Self::spawn_and_wait_with_kv(exe, model_id, model_path, gpu_layers, false)
            }
        }
    }

    fn spawn_and_wait_with_kv(
        exe: &Path,
        model_id: &str,
        model_path: &Path,
        gpu_layers: u32,
        quantized_kv: bool,
    ) -> Result<RunningBrain, String> {
        let port = find_free_port();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let threads = if gpu_layers > 0 {
            (cores / 2).clamp(2, 4)
        } else {
            (cores / 4).clamp(1, 2)
        };
        let ctx_size = if gpu_layers > 0 { "4096" } else { "2048" };

        let mut args: Vec<String> = vec![
            "-m".into(),
            model_path.to_string_lossy().into_owned(),
            "--host".into(),
            "127.0.0.1".into(),
            "--port".into(),
            port.to_string(),
            "-c".into(),
            ctx_size.into(),
            "-np".into(),
            "1".into(),
            "-b".into(),
            "256".into(),
            "-ub".into(),
            "128".into(),
            "-t".into(),
            threads.to_string(),
            "-ngl".into(),
            gpu_layers.to_string(),
            "--no-warmup".into(),
            "--no-webui".into(),
        ];
        if quantized_kv {
            args.extend([
                "-ctk".into(),
                "q8_0".into(),
                "-ctv".into(),
                "q8_0".into(),
                "-fa".into(),
                "on".into(),
            ]);
        }

        let mut cmd = Command::new(exe);
        cmd.current_dir(exe.parent().unwrap_or_else(|| Path::new(".")))
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
            cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn llama-server: {e}"))?;

        let deadline = Instant::now() + STARTUP_TIMEOUT;
        let health_url = format!("http://127.0.0.1:{port}/health");
        while Instant::now() < deadline {
            if let Ok(Some(code)) = child.try_wait() {
                return Err(format!("llama-server exited early ({code})"));
            }
            if let Ok(resp) = ureq::get(&health_url).timeout(Duration::from_millis(1200)).call() {
                if resp.status() >= 200 && resp.status() < 300 {
                    return Ok(RunningBrain {
                        child,
                        port,
                        model_id: model_id.to_string(),
                        model_path: model_path.to_path_buf(),
                        gpu_layers,
                        last_used: Instant::now(),
                    });
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }

        let _ = child.kill();
        let _ = child.wait();
        Err("Timed out waiting for llama-server /health".to_string())
    }

    fn ensure_running(&self, requested_model: Option<&str>) -> Result<(u16, String, u32), String> {
        let _switch_guard = self.switch_lock.lock().unwrap();
        let exe = executable_path()
            .ok_or_else(|| "Local Brain runtime (llama-server) is not installed yet.".to_string())?;
        let model_id = resolve_model_id(requested_model)
            .ok_or_else(|| "No Local Brain GGUF model found in stt-models/.".to_string())?;
        let model_path = model_gguf_path(&model_id);

        {
            let mut guard = self.inner.lock().unwrap();
            if let Some(rb) = guard.as_mut() {
                let alive = matches!(rb.child.try_wait(), Ok(None));
                if alive && rb.model_path == model_path {
                    rb.last_used = Instant::now();
                    return Ok((rb.port, rb.model_id.clone(), rb.gpu_layers));
                }
                let _ = rb.child.kill();
                let _ = rb.child.wait();
                *guard = None;
            }
        }

        let backend = detect_brain_gpu_backend();
        let rb = if backend != "cpu" {
            match Self::spawn_and_wait(&exe, &model_id, &model_path, 99) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("[Brain] GPU startup ({backend}) failed ({e}), falling back to CPU");
                    Self::spawn_and_wait(&exe, &model_id, &model_path, 0)?
                }
            }
        } else {
            Self::spawn_and_wait(&exe, &model_id, &model_path, 0)?
        };

        let out = (rb.port, rb.model_id.clone(), rb.gpu_layers);
        *self.inner.lock().unwrap() = Some(rb);
        Ok(out)
    }

    pub fn complete(&self, req: BrainCompleteRequest) -> Result<(String, String, u32), String> {
        let (port, model_id, gpu_layers) = self.ensure_running(req.model.as_deref())?;
        let mut messages = Vec::new();
        if let Some(sys) = req.system_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            messages.push(json!({ "role": "system", "content": sys }));
        }
        messages.push(json!({ "role": "user", "content": req.prompt }));

        let mut body = json!({
            "model": model_id,
            "temperature": req.temperature.unwrap_or(0.15),
            "top_p": 0.9,
            "repeat_penalty": 1.08,
            "repeat_last_n": 64,
            "max_tokens": req.max_tokens.unwrap_or(1024),
            "messages": messages,
        });

        if let Some(schema) = req.json_schema {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": {
                    "name": "response_schema",
                    "strict": true,
                    "schema": schema
                }
            });
        }

        if model_id.to_lowercase().contains("qwen3") {
            body["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }

        let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
        let resp = ureq::post(&url)
            .timeout(Duration::from_secs(90))
            .set("Content-Type", "application/json")
            .send_json(body)
            .map_err(|e| match e {
                ureq::Error::Status(code, resp) => {
                    let body_text = resp.into_string().unwrap_or_default();
                    let detail = body_text.trim();
                    if detail.is_empty() {
                        format!("Local Brain completion failed (HTTP {code})")
                    } else {
                        format!("Local Brain completion failed (HTTP {code}): {detail}")
                    }
                }
                other => format!("Local Brain completion failed: {other}"),
            })?;

        let data: Value = resp
            .into_json()
            .map_err(|e| format!("Invalid Local Brain JSON response: {e}"))?;

        let raw = data
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or("");

        if let Some(rb) = self.inner.lock().unwrap().as_mut() {
            rb.last_used = Instant::now();
        }

        Ok((strip_think_tags(raw), model_id, gpu_layers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_qwen3_think_blocks() {
        assert_eq!(strip_think_tags("<think>step 1</think>{\"ok\":true}"), "{\"ok\":true}");
        assert_eq!(strip_think_tags("  hello  "), "hello");
    }
}


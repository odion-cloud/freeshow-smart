use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    /// FreeShow official REST API URL (Settings -> Connection -> REST port, default 5506)
    pub freeshow_rest_url: String,
    /// Optional FreeShow API password / Bearer token
    pub freeshow_auth_key: String,
    /// Folder containing FreeShow .fsb Bible JSON files
    pub bibles_dir: String,
    /// Active Bible filename inside bibles_dir (e.g. "King James Version.fsb")
    pub bible_file: String,
    /// Optional FreeShow Bible ID to pass with start_scripture
    pub freeshow_bible_id: String,
    /// Folder containing TinyASR model files (en-ru-uk.tzf + silero_vad.onnx)
    pub model_dir: String,
    /// Currently selected curated model ID (e.g. "tinyasr-en", "peel-listen-1", "sherpa-parakeet-v2-en")
    pub active_model: String,
    /// Optional Minko voice isolation toggle (default OFF to conserve CPU)
    pub voice_isolation: bool,
    /// Folder where daily live transcripts are appended (.txt)
    pub notes_dir: String,
    /// CPU threads reserved for local inference (1-2 recommended to keep FreeShow UI smooth)
    pub threads: usize,
    /// Beam width for full-context sentence-end pass (1=fastest, 3=best Bible biasing)
    pub beam: usize,
    /// Auto-project detected scriptures directly to FreeShow via REST API
    pub auto_present: bool,
    /// Confidence gate matching FreeShow Settings ("ask", "highest", "high", "medium")
    pub auto_present_mode: String,
    /// Spoken language code ("en", "ru", "uk")
    pub language: String,
    /// Preferred input microphone name (empty = system default)
    pub mic_device: String,
    /// Per-reference cooldown in seconds to avoid duplicate re-triggers
    pub cooldown_sec: u64,
    /// HTTP control panel port for the standalone Rust AI daemon
    pub daemon_port: u16,
    /// Native WebSocket broadcast port for live companion/panel streaming
    pub ws_port: u16,
    /// Max finalized words retained in RAM for live display (disk file keeps full sermon)
    pub transcript_ram_words: usize,
    /// Optional custom keyterms (pastor names, church terms) for TinyASR ContextGraph
    pub custom_keyterms: Vec<String>,
}

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

pub fn default_appdata_freeshow() -> PathBuf {
    env_path("APPDATA")
        .unwrap_or_else(|| PathBuf::from("."))
        .join("freeshow")
}

pub fn default_bin_dir() -> PathBuf {
    default_appdata_freeshow().join("bin")
}

pub fn default_documents_freeshow() -> PathBuf {
    let home = env_path("USERPROFILE")
        .or_else(|| env_path("HOME"))
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Documents").join("FreeShow")
}

pub fn config_file_path() -> PathBuf {
    default_appdata_freeshow().join("ai-smart-rust.json")
}

impl Default for DaemonConfig {
    fn default() -> Self {
        let appdata = default_appdata_freeshow();
        let docs = default_documents_freeshow();
        Self {
            freeshow_rest_url: "http://127.0.0.1:5506".to_string(),
            freeshow_auth_key: String::new(),
            bibles_dir: docs.join("Bibles").to_string_lossy().to_string(),
            bible_file: "King James Version.fsb".to_string(),
            freeshow_bible_id: String::new(),
            model_dir: appdata
                .join("bin")
                .join("stt-models")
                .join("tinyasr-en")
                .to_string_lossy()
                .to_string(),
            active_model: "tinyasr-en".to_string(),
            voice_isolation: false,
            notes_dir: docs.join("Notes").to_string_lossy().to_string(),
            threads: 2,
            beam: 2,
            auto_present: true,
            auto_present_mode: "high".to_string(),
            language: "en".to_string(),
            mic_device: String::new(),
            cooldown_sec: 15,
            daemon_port: 5520,
            ws_port: 5521,
            transcript_ram_words: 120,
            custom_keyterms: Vec::new(),
        }
    }
}

impl DaemonConfig {
    pub fn load_or_create() -> Self {
        let path = config_file_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<DaemonConfig>(&raw) {
                cfg.sanitize();
                return cfg;
            }
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create config dir failed: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| format!("serialize config failed: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("write config failed: {e}"))
    }

    pub fn sanitize(&mut self) {
        self.threads = self.threads.clamp(1, 4);
        self.beam = self.beam.clamp(1, 4);
        self.cooldown_sec = self.cooldown_sec.clamp(1, 120);
        self.transcript_ram_words = self.transcript_ram_words.clamp(30, 500);
        if self.daemon_port == 0 {
            self.daemon_port = 5520;
        }
        if self.ws_port == 0 {
            self.ws_port = 5521;
        }
        if !matches!(self.auto_present_mode.as_str(), "ask" | "highest" | "high" | "medium") {
            self.auto_present_mode = "high".to_string();
        }
        if self.freeshow_rest_url.trim().is_empty() {
            self.freeshow_rest_url = "http://127.0.0.1:5506".to_string();
        }
        if self.language.trim().is_empty() {
            self.language = "en".to_string();
        }
        if self.active_model.trim().is_empty()
            || matches!(self.active_model.as_str(), "miskal-en" | "kirinki-110m" | "tinyasr-spark-en")
        {
            self.active_model = "tinyasr-en".to_string();
        }
    }
}

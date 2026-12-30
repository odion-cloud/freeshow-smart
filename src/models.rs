use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::default_bin_dir;

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub runtime: &'static str,
    pub note: &'static str,
    pub installed: bool,
    pub active: bool,
    pub size_bytes: u64,
    pub path: String,
    pub native_rust: bool,
}

struct ModelSpec {
    id: &'static str,
    name: &'static str,
    group: &'static str,
    runtime: &'static str,
    note: &'static str,
    rel_dir: &'static str,
    required_files: &'static [&'static str],
    native_rust: bool,
}

const CURATED_MODELS: &[ModelSpec] = &[
    ModelSpec {
        id: "peel-listen-1",
        name: "Peel Listen 1 (71 MB INT8)",
        group: "stt",
        runtime: "sherpa",
        note: "31.1× RT CPU · clean punctuation & casing",
        rel_dir: "stt-models/peel-listen-1",
        required_files: &["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"],
        native_rust: false,
    },
    ModelSpec {
        id: "tinyasr-en",
        name: "Telegram TinyASR INT4 (38 MB)",
        group: "stt",
        runtime: "tinyasr",
        note: "6.7× RT native Rust · ~80 MB RAM · zero renderer lag",
        rel_dir: "stt-models/tinyasr-en",
        required_files: &[],
        native_rust: true,
    },
    ModelSpec {
        id: "miskal-en",
        name: "Freya Miskal Nano EN (7.7 MB Pure Rust)",
        group: "stt",
        runtime: "miskal",
        note: "7.7 MB · <40 MB RAM · 40–130× RT pure-Rust CPU (ultra-light English)",
        rel_dir: "stt-models/miskal-en",
        required_files: &["miskal-en.fry", "spm-en-1024-v1.model"],
        native_rust: true,
    },
    ModelSpec {
        id: "kirinki-110m",
        name: "Kirinki-110M (Parakeet TDT INT8)",
        group: "stt",
        runtime: "kirinki",
        note: "English dictation model · native Rust ONNX Runtime",
        rel_dir: "stt-models/kirinki-110m",
        required_files: &["encoder.int8.onnx", "decoder.onnx", "joint_decision.onnx", "parakeet_vocab.json", "fb.bin", "window.bin"],
        native_rust: true,
    },
    ModelSpec {
        id: "sherpa-parakeet-v2-en",
        name: "Sherpa Parakeet TDT 0.6B v2 EN",
        group: "stt",
        runtime: "sherpa",
        note: "3.7× RT CPU · 5.9% WER highest local accuracy",
        rel_dir: "stt-models/sherpa-parakeet-v2-en",
        required_files: &["tokens.txt"],
        native_rust: false,
    },
    ModelSpec {
        id: "cohere-nano-q4",
        name: "Cohere Transcribe 2 Nano (4-bit)",
        group: "stt",
        runtime: "tstt",
        note: "2.4× RT CPU · strong accent recovery",
        rel_dir: "stt-models/cohere-nano-q4",
        required_files: &["cohere_nano.q4.tstt"],
        native_rust: false,
    },
    ModelSpec {
        id: "earshot-nano-q4",
        name: "Cohere Transcribe 2 Nano (WebGPU)",
        group: "stt",
        runtime: "earshot",
        note: "GPU-accelerated via WebGPU",
        rel_dir: "stt-models/earshot-nano-q4",
        required_files: &["manifest.json"],
        native_rust: false,
    },
    ModelSpec {
        id: "minko-voice-isolation",
        name: "Minko Voice Isolation (PIT INT8)",
        group: "addon",
        runtime: "addon",
        note: "8.3 MB speaker-separation ONNX (optional, OFF by default)",
        rel_dir: "voice-isolation",
        required_files: &["voicelock_pit_int8.onnx"],
        native_rust: true,
    },
    ModelSpec {
        id: "gtcrn-denoiser",
        name: "GTCRN 16 kHz AI Denoiser",
        group: "addon",
        runtime: "addon",
        note: "536 KB ultra-fast MIT neural denoiser",
        rel_dir: "speech-denoiser/gtcrn",
        required_files: &["gtcrn_simple.onnx"],
        native_rust: false,
    },
    ModelSpec {
        id: "dpdfnet-denoiser",
        name: "DPDFNet Heavy Room AI Denoiser",
        group: "addon",
        runtime: "addon",
        note: "8.8 MB dual-path RNN echo/noise suppressor",
        rel_dir: "speech-denoiser/dpdfnet",
        required_files: &["dpdfnet_baseline.onnx"],
        native_rust: false,
    },
    ModelSpec {
        id: "yamnet-scene",
        name: "YAMNet Sanctuary Scene Classifier",
        group: "addon",
        runtime: "addon",
        note: "Detects worship singing, applause, and choir pads",
        rel_dir: "scene-classifier",
        required_files: &["yamnet.tflite", "yamnet_label_list.txt"],
        native_rust: false,
    },
    ModelSpec {
        id: "wespeaker-voice-lock",
        name: "Pastor Voice Lock (WeSpeaker ResNet34)",
        group: "addon",
        runtime: "addon",
        note: "27.9 MB voice-print lock onto pulpit preacher",
        rel_dir: "voice-lock",
        required_files: &["voxceleb_resnet34_LM.onnx"],
        native_rust: false,
    },
    ModelSpec {
        id: "brain-lfm25-350m",
        name: "LiquidAI LFM2.5 350M Instruct (Recommended Fast Brain)",
        group: "brain",
        runtime: "brain",
        note: "229 MB Q4_K_M GGUF — fast hybrid CPU/GPU JSON & outline brain",
        rel_dir: "stt-models/brain-lfm25-350m",
        required_files: &["model.gguf"],
        native_rust: true,
    },
    ModelSpec {
        id: "brain-qwen25-05b",
        name: "Qwen 2.5 0.5B Instruct (Tiny Brain)",
        group: "brain",
        runtime: "brain",
        note: "491 MB GGUF for live sermon outlines & notes",
        rel_dir: "stt-models/brain-qwen25-05b",
        required_files: &["model.gguf"],
        native_rust: false,
    },
    ModelSpec {
        id: "brain-qwen3-06b",
        name: "Qwen 3 0.6B Instruct (Sharp JSON Brain)",
        group: "brain",
        runtime: "brain",
        note: "397 MB GGUF for structured outlines & typo repair",
        rel_dir: "stt-models/brain-qwen3-06b",
        required_files: &["model.gguf"],
        native_rust: false,
    },
];

fn dir_size(path: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total += meta.len();
            } else if meta.is_dir() {
                total += dir_size(&p);
            }
        }
    }
    total
}

fn check_tinyasr_installed(dir: &Path) -> bool {
    let has_model = dir.join("en-ru-uk.tzf").is_file() || dir.join("en-ru-uk.tzf.gz").is_file();
    let has_vad = dir.join("silero_vad.onnx").is_file() || dir.join("silero_vad.onnx.gz").is_file();
    has_model && has_vad
}

fn check_parakeet_installed(dir: &Path) -> bool {
    if !dir.join("tokens.txt").is_file() {
        return false;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    let mut enc = false;
    let mut dec = false;
    let mut joiner = false;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.starts_with("encoder") && n.ends_with(".onnx") {
            enc = true;
        } else if n.starts_with("decoder") && n.ends_with(".onnx") {
            dec = true;
        } else if n.starts_with("joiner") && n.ends_with(".onnx") {
            joiner = true;
        }
    }
    enc && dec && joiner
}

pub fn model_dir_for(id: &str) -> Option<PathBuf> {
    let bin = default_bin_dir();
    CURATED_MODELS
        .iter()
        .find(|m| m.id == id)
        .map(|m| bin.join(m.rel_dir))
}

pub fn scan_models(active_model: &str) -> Vec<ModelInfo> {
    let bin = default_bin_dir();
    CURATED_MODELS
        .iter()
        .map(|spec| {
            let p = bin.join(spec.rel_dir);
            let installed = if spec.id == "tinyasr-en" {
                check_tinyasr_installed(&p)
            } else if spec.id == "sherpa-parakeet-v2-en" {
                check_parakeet_installed(&p)
            } else {
                spec.required_files.iter().all(|f| {
                    let fp = p.join(f);
                    fp.is_file() && fs::metadata(&fp).map(|m| m.len() > 64).unwrap_or(false)
                })
            };
            let size_bytes = if installed {
                if spec.group == "addon" && spec.required_files.len() == 1 {
                    fs::metadata(p.join(spec.required_files[0])).map(|m| m.len()).unwrap_or(0)
                } else {
                    dir_size(&p)
                }
            } else {
                0
            };
            ModelInfo {
                id: spec.id,
                name: spec.name,
                group: spec.group,
                runtime: spec.runtime,
                note: spec.note,
                installed,
                active: spec.id == active_model,
                size_bytes,
                path: p.to_string_lossy().to_string(),
                native_rust: spec.native_rust,
            }
        })
        .collect()
}

pub fn is_valid_model_id(id: &str) -> bool {
    CURATED_MODELS.iter().any(|m| m.id == id && m.group == "stt")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_list_excludes_bloated_and_pruned() {
        let ids: Vec<&str> = CURATED_MODELS.iter().map(|m| m.id).collect();
        assert!(ids.contains(&"peel-listen-1"));
        assert!(ids.contains(&"tinyasr-en"));
        assert!(ids.contains(&"miskal-en"));
        assert!(ids.contains(&"kirinki-110m"));
        assert!(ids.contains(&"minko-voice-isolation"));
        assert!(!ids.contains(&"earshot-large-q4"));
        assert!(!ids.contains(&"brain-qwen25-15b"));
        assert!(!ids.contains(&"sherpa-nemotron-160ms"));
    }
}


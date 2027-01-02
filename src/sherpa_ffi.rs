//! Exact FFI bindings for `sherpa-onnx-c-api.dll` v2.0.4 (dynamically loaded via libloading).
//! Every #[repr(C)] struct matches `sherpa-onnx/c-api/c-api.h` from tag v2.0.4 byte-for-byte.

use libloading::Library;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_float, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;

#[repr(C)]
#[derive(Copy, Clone)]
struct FeatureConfig {
    sample_rate: i32,
    feature_dim: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineTransducerModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    joiner: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineParaformerModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineNemoEncDecCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineWhisperModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    language: *const c_char,
    task: *const c_char,
    tail_paddings: i32,
    enable_token_timestamps: i32,
    enable_segment_timestamps: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineTdnnModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineSenseVoiceModelConfig {
    model: *const c_char,
    language: *const c_char,
    use_itn: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineMoonshineModelConfig {
    preprocessor: *const c_char,
    encoder: *const c_char,
    uncached_decoder: *const c_char,
    cached_decoder: *const c_char,
    merged_decoder: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineFireRedAsrModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineDolphinModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineZipformerCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineCanaryModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    src_lang: *const c_char,
    tgt_lang: *const c_char,
    use_pnc: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineWenetCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineOmnilingualAsrCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineMedAsrCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineFunASRNanoModelConfig {
    encoder_adaptor: *const c_char,
    llm: *const c_char,
    embedding: *const c_char,
    tokenizer: *const c_char,
    system_prompt: *const c_char,
    user_prompt: *const c_char,
    max_new_tokens: i32,
    temperature: c_float,
    top_p: c_float,
    seed: i32,
    language: *const c_char,
    itn: i32,
    hotwords: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineFireRedAsrCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineQwen3ASRModelConfig {
    conv_frontend: *const c_char,
    encoder: *const c_char,
    decoder: *const c_char,
    tokenizer: *const c_char,
    max_total_len: i32,
    max_new_tokens: i32,
    temperature: c_float,
    top_p: c_float,
    seed: i32,
    hotwords: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineCohereTranscribeModelConfig {
    encoder: *const c_char,
    decoder: *const c_char,
    language: *const c_char,
    use_punct: i32,
    use_itn: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineW2vBertCtcModelConfig {
    model: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct KaldiModelConfig {
    model_dir: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineModelConfig {
    transducer: OfflineTransducerModelConfig,
    paraformer: OfflineParaformerModelConfig,
    nemo_ctc: OfflineNemoEncDecCtcModelConfig,
    whisper: OfflineWhisperModelConfig,
    tdnn: OfflineTdnnModelConfig,
    tokens: *const c_char,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
    model_type: *const c_char,
    modeling_unit: *const c_char,
    bpe_vocab: *const c_char,
    telespeech_ctc: *const c_char,
    sense_voice: OfflineSenseVoiceModelConfig,
    moonshine: OfflineMoonshineModelConfig,
    fire_red_asr: OfflineFireRedAsrModelConfig,
    dolphin: OfflineDolphinModelConfig,
    zipformer_ctc: OfflineZipformerCtcModelConfig,
    canary: OfflineCanaryModelConfig,
    wenet_ctc: OfflineWenetCtcModelConfig,
    omnilingual: OfflineOmnilingualAsrCtcModelConfig,
    medasr: OfflineMedAsrCtcModelConfig,
    funasr_nano: OfflineFunASRNanoModelConfig,
    fire_red_asr_ctc: OfflineFireRedAsrCtcModelConfig,
    qwen3_asr: OfflineQwen3ASRModelConfig,
    cohere_transcribe: OfflineCohereTranscribeModelConfig,
    w2v_bert_ctc: OfflineW2vBertCtcModelConfig,
    kaldi: KaldiModelConfig,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineLMConfig {
    model: *const c_char,
    scale: c_float,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct HomophoneReplacerConfig {
    dict_dir: *const c_char,
    lexicon: *const c_char,
    rule_fsts: *const c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineCtcFstDecoderConfig {
    graph: *const c_char,
    max_active: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct OfflineRecognizerConfig {
    feat_config: FeatureConfig,
    model_config: OfflineModelConfig,
    lm_config: OfflineLMConfig,
    decoding_method: *const c_char,
    max_active_paths: i32,
    hotwords_file: *const c_char,
    hotwords_score: c_float,
    rule_fsts: *const c_char,
    rule_fars: *const c_char,
    blank_penalty: c_float,
    hr: HomophoneReplacerConfig,
    ctc_fst_decoder_config: OfflineCtcFstDecoderConfig,
}

#[repr(C)]
struct OfflineRecognizerResult {
    text: *const c_char,
    timestamps: *mut c_float,
    count: i32,
    tokens: *const c_char,
    tokens_arr: *const *const c_char,
    json: *const c_char,
    lang: *const c_char,
    emotion: *const c_char,
    event: *const c_char,
    durations: *mut c_float,
    ys_log_probs: *mut c_float,
    segment_timestamps: *const c_float,
    segment_durations: *const c_float,
    segment_texts: *const c_char,
    segment_texts_arr: *const *const c_char,
    segment_count: i32,
}

type FnCreateRecognizer = unsafe extern "C" fn(*const OfflineRecognizerConfig) -> *mut c_void;
type FnDestroyRecognizer = unsafe extern "C" fn(*mut c_void);
type FnCreateStream = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type FnDestroyStream = unsafe extern "C" fn(*mut c_void);
type FnAcceptWaveform = unsafe extern "C" fn(*mut c_void, c_int, *const c_float, c_int);
type FnDecodeStream = unsafe extern "C" fn(*mut c_void, *mut c_void);
type FnGetResult = unsafe extern "C" fn(*mut c_void) -> *const OfflineRecognizerResult;
type FnDestroyResult = unsafe extern "C" fn(*const OfflineRecognizerResult);

pub fn resolve_sherpa_dll() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("SHERPA_ONNX_DLL") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("sherpa-onnx-c-api.dll"));
        }
    }
    if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local_appdata)
                .join("Programs")
                .join("FreeShow")
                .join("resources")
                .join("app.asar.unpacked")
                .join("node_modules")
                .join("sherpa-onnx-win-x64")
                .join("sherpa-onnx-c-api.dll"),
        );
    }
    candidates.push(PathBuf::from(
        r"c:\laragon\www\FreeShow\node_modules\sherpa-onnx-win-x64\sherpa-onnx-c-api.dll",
    ));
    candidates.into_iter().find(|p| p.is_file())
}

fn find_model_file(dir: &Path, prefix: &str, suffix: &str) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    let mut matches: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
            name.starts_with(prefix) && name.ends_with(suffix)
        })
        .collect();
    matches.sort_by_key(|p| {
        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
        (if n.contains(".int8.") { 0 } else { 1 }, n)
    });
    matches.into_iter().next()
}

pub struct SherpaOfflineEngine {
    _ort_lib: Option<Library>,
    _lib: Library,
    recognizer: *mut c_void,
    fn_destroy_rec: FnDestroyRecognizer,
    fn_create_stream: FnCreateStream,
    fn_destroy_stream: FnDestroyStream,
    fn_accept: FnAcceptWaveform,
    fn_decode: FnDecodeStream,
    fn_get_result: FnGetResult,
    fn_destroy_result: FnDestroyResult,
    is_peel: bool,
}

unsafe impl Send for SherpaOfflineEngine {}

impl SherpaOfflineEngine {
    pub fn load(model_dir: &Path, model_type: &str, threads: usize, is_peel: bool) -> Result<Self, String> {
        let dll = resolve_sherpa_dll()
            .ok_or_else(|| "sherpa-onnx-c-api.dll not found beside freeshow-smart.exe".to_string())?;
        let encoder = find_model_file(model_dir, "encoder", ".onnx")
            .ok_or_else(|| format!("encoder*.onnx missing in {}", model_dir.display()))?;
        let decoder = find_model_file(model_dir, "decoder", ".onnx")
            .ok_or_else(|| format!("decoder*.onnx missing in {}", model_dir.display()))?;
        let joiner = find_model_file(model_dir, "joiner", ".onnx")
            .ok_or_else(|| format!("joiner*.onnx missing in {}", model_dir.display()))?;
        let tokens = model_dir.join("tokens.txt");
        if !tokens.is_file() {
            return Err(format!("tokens.txt missing in {}", model_dir.display()));
        }

        let c_enc = CString::new(encoder.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_dec = CString::new(decoder.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_joi = CString::new(joiner.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_tok = CString::new(tokens.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_prov = CString::new("cpu").unwrap();
        let c_type = CString::new(model_type).map_err(|e| e.to_string())?;
        // Upstream BananaPeelLabs/peel-listen-1 uses modified_beam_search (max_active_paths=4) for best accuracy;
        // Parakeet TDT uses greedy_search for maximum CPU throughput.
        let c_method = CString::new(if is_peel { "modified_beam_search" } else { "greedy_search" }).unwrap();

        unsafe {
            // Preload sibling onnxruntime.dll (v1.28.2) so Windows does NOT bind System32's older v1.17.1
            let _ort_lib = dll.parent().and_then(|dir| {
                let ort_path = dir.join("onnxruntime.dll");
                if ort_path.is_file() {
                    let _ = Library::new(dir.join("onnxruntime_providers_shared.dll"));
                    Library::new(&ort_path).ok()
                } else {
                    None
                }
            });
            let lib = Library::new(&dll).map_err(|e| format!("Failed loading {}: {e}", dll.display()))?;
            let fn_create_rec: FnCreateRecognizer = *lib
                .get::<FnCreateRecognizer>(b"SherpaOnnxCreateOfflineRecognizer\0")
                .map_err(|e| e.to_string())?;
            let fn_destroy_rec: FnDestroyRecognizer = *lib
                .get::<FnDestroyRecognizer>(b"SherpaOnnxDestroyOfflineRecognizer\0")
                .map_err(|e| e.to_string())?;
            let fn_create_stream: FnCreateStream = *lib
                .get::<FnCreateStream>(b"SherpaOnnxCreateOfflineStream\0")
                .map_err(|e| e.to_string())?;
            let fn_destroy_stream: FnDestroyStream = *lib
                .get::<FnDestroyStream>(b"SherpaOnnxDestroyOfflineStream\0")
                .map_err(|e| e.to_string())?;
            let fn_accept: FnAcceptWaveform = *lib
                .get::<FnAcceptWaveform>(b"SherpaOnnxAcceptWaveformOffline\0")
                .map_err(|e| e.to_string())?;
            let fn_decode: FnDecodeStream = *lib
                .get::<FnDecodeStream>(b"SherpaOnnxDecodeOfflineStream\0")
                .map_err(|e| e.to_string())?;
            let fn_get_result: FnGetResult = *lib
                .get::<FnGetResult>(b"SherpaOnnxGetOfflineStreamResult\0")
                .map_err(|e| e.to_string())?;
            let fn_destroy_result: FnDestroyResult = *lib
                .get::<FnDestroyResult>(b"SherpaOnnxDestroyOfflineRecognizerResult\0")
                .map_err(|e| e.to_string())?;

            let mut cfg: OfflineRecognizerConfig = std::mem::zeroed();
            cfg.feat_config.sample_rate = 16_000;
            cfg.feat_config.feature_dim = 80;
            cfg.model_config.transducer.encoder = c_enc.as_ptr();
            cfg.model_config.transducer.decoder = c_dec.as_ptr();
            cfg.model_config.transducer.joiner = c_joi.as_ptr();
            cfg.model_config.tokens = c_tok.as_ptr();
            cfg.model_config.num_threads = threads.clamp(1, 4) as i32;
            cfg.model_config.debug = 0;
            cfg.model_config.provider = c_prov.as_ptr();
            cfg.model_config.model_type = c_type.as_ptr();
            cfg.decoding_method = c_method.as_ptr();
            cfg.max_active_paths = 4;

            let recognizer = fn_create_rec(&cfg);
            if recognizer.is_null() {
                return Err(format!("SherpaOnnxCreateOfflineRecognizer returned null for {}", model_dir.display()));
            }

            Ok(Self {
                _ort_lib,
                _lib: lib,
                recognizer,
                fn_destroy_rec,
                fn_create_stream,
                fn_destroy_stream,
                fn_accept,
                fn_decode,
                fn_get_result,
                fn_destroy_result,
                is_peel,
            })
        }
    }

    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String, String> {
        if samples.is_empty() {
            return Ok(String::new());
        }
        // Peel Listen 1 needs >= 1.0s input
        let padded_buf: Vec<f32>;
        let audio = if self.is_peel && samples.len() < 16_000 {
            let mut b = vec![0.0_f32; 16_000];
            b[..samples.len()].copy_from_slice(samples);
            padded_buf = b;
            &padded_buf[..]
        } else {
            samples
        };

        unsafe {
            let stream = (self.fn_create_stream)(self.recognizer);
            if stream.is_null() {
                return Err("SherpaOnnxCreateOfflineStream returned null".to_string());
            }
            (self.fn_accept)(stream, 16_000, audio.as_ptr(), audio.len() as c_int);
            (self.fn_decode)(self.recognizer, stream);
            let res_ptr = (self.fn_get_result)(stream);
            let text = if !res_ptr.is_null() && !(*res_ptr).text.is_null() {
                CStr::from_ptr((*res_ptr).text).to_string_lossy().to_string()
            } else {
                String::new()
            };
            if !res_ptr.is_null() {
                (self.fn_destroy_result)(res_ptr);
            }
            (self.fn_destroy_stream)(stream);
            if text.is_empty() {
                return Ok(String::new());
            }
            if self.is_peel {
                Ok(crate::audio_pipeline::detokenize_peel_text(&text))
            } else {
                Ok(text.trim().to_string())
            }
        }
    }

    /// Unused helper guard to verify ptr import stays clean.
    #[allow(dead_code)]
    fn _check_null() -> *const c_char {
        ptr::null()
    }
}

impl Drop for SherpaOfflineEngine {
    fn drop(&mut self) {
        if !self.recognizer.is_null() {
            unsafe {
                (self.fn_destroy_rec)(self.recognizer);
            }
            self.recognizer = ptr::null_mut();
        }
    }
}

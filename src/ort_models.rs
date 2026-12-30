use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f32::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// Detects available native GPU acceleration provider for ONNX/Sherpa/Brain inference.
pub fn detect_gpu_acceleration() -> &'static str {
    if cfg!(target_os = "macos") {
        return "metal";
    }
    let check_dir = |dir: &Path| -> Option<&'static str> {
        if dir.join("onnxruntime_providers_cuda.dll").is_file() || dir.join("ggml-cuda.dll").is_file() {
            return Some("cuda");
        }
        if dir.join("DirectML.dll").is_file() {
            return Some("directml");
        }
        if dir.join("ggml-vulkan.dll").is_file() || dir.join("libggml-vulkan.so").is_file() {
            return Some("vulkan");
        }
        None
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(b) = check_dir(dir) {
                return b;
            }
        }
    }
    if let Some(b) = check_dir(&crate::config::default_bin_dir().join("brain-runtime")) {
        return b;
    }
    "cpu"
}

const SAMPLE_RATE: usize = 16_000;
const KIRINKI_MAX_SAMPLES: usize = 15 * SAMPLE_RATE; // 240_000
const KIRINKI_OVERLAP_SAMPLES: usize = 2 * SAMPLE_RATE; // 32_000
const KIRINKI_STEP_SAMPLES: usize = KIRINKI_MAX_SAMPLES - KIRINKI_OVERLAP_SAMPLES; // 208_000
const KIRINKI_BLANK_ID: i32 = 1024;
const KIRINKI_DECODER_HIDDEN: usize = 640;
const KIRINKI_MAX_SYMS_PER_STEP: usize = 10;

const MINKO_N_FFT: usize = 512;
const MINKO_HOP: usize = 128;
const MINKO_BINS: usize = MINKO_N_FFT / 2 + 1; // 257
const MINKO_FRAMES: usize = 201;
const MINKO_WINDOW_SAMPLES: usize = (MINKO_FRAMES - 1) * MINKO_HOP; // 25_600 (1.60s)

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

pub fn resolve_onnxruntime_dll() -> Option<PathBuf> {
    if let Ok(env_p) = std::env::var("ORT_DYLIB_PATH") {
        let p = PathBuf::from(env_p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("onnxruntime.dll"));
            candidates.push(dir.join("libonnxruntime.so"));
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
                .join("onnxruntime.dll"),
        );
    }
    candidates.push(PathBuf::from(r"c:\laragon\www\FreeShow\node_modules\sherpa-onnx-win-x64\onnxruntime.dll"));
    if let Ok(appdata) = std::env::var("APPDATA") {
        candidates.push(PathBuf::from(appdata).join("freeshow").join("bin").join("sherpa-onnx").join("onnxruntime.dll"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn ensure_ort_env() -> Result<&'static Environment, String> {
    let res = ORT_ENV.get_or_init(|| {
        let dll = resolve_onnxruntime_dll().ok_or_else(|| {
            "onnxruntime.dll not found. Place it beside freeshow-smart.exe or set ORT_DYLIB_PATH.".to_string()
        })?;
        let env = ort::init_from(&dll)
            .map_err(|e| format!("Failed to load ORT from {}: {e}", dll.display()))?
            .with_name("freeshow-smart")
            .build()
            .map_err(|e| format!("ORT env init failed: {e}"))?;
        Ok(env)
    });
    match res {
        Ok(e) => Ok(e),
        Err(msg) => Err(msg.clone()),
    }
}

fn read_f32_bin(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| format!("read {} failed: {e}", path.display()))?;
    if bytes.len() % 4 != 0 {
        return Err(format!("{} size not multiple of 4", path.display()));
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for c in bytes.chunks_exact(4) {
        out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
    }
    Ok(out)
}

fn reflect_index(idx: isize, n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let period = (2 * (n - 1)) as isize;
    let mut m = idx % period;
    if m < 0 {
        m += period;
    }
    if m >= n as isize {
        m = period - m;
    }
    m as usize
}

fn reflect_pad(sig: &[f32], pad: usize) -> Vec<f32> {
    let n = sig.len();
    let mut out = vec![0.0_f32; n + 2 * pad];
    if n == 0 {
        return out;
    }
    if n == 1 {
        out.fill(sig[0]);
        return out;
    }
    for i in 0..pad {
        out[i] = sig[reflect_index(pad as isize - i as isize, n)];
    }
    out[pad..pad + n].copy_from_slice(sig);
    for i in 0..pad {
        out[pad + n + i] = sig[reflect_index(n as isize - 2 - i as isize, n)];
    }
    out
}

// ---------- Kirinki-110M (Parakeet-TDT-110M INT8) ----------

struct KirinkiMel {
    r2c: Arc<dyn RealToComplex<f32>>,
    fb: Vec<f32>,     // [80, 257]
    window: Vec<f32>, // [400]
}

impl KirinkiMel {
    fn load(model_dir: &Path) -> Result<Self, String> {
        let fb = read_f32_bin(&model_dir.join("fb.bin"))?;
        let window = read_f32_bin(&model_dir.join("window.bin"))?;
        if fb.len() != 80 * 257 || window.len() != 400 {
            return Err(format!("Unexpected Kirinki mel assets: fb={}, win={}", fb.len(), window.len()));
        }
        let mut planner = RealFftPlanner::<f32>::new();
        let r2c = planner.plan_fft_forward(512);
        Ok(Self { r2c, fb, window })
    }

    /// Returns `[80, t_mel]` flattened row-major (matches encoder `audio_signal: [1, 80, T]`).
    fn extract(&self, samples: &[f32]) -> (Vec<f32>, usize) {
        if samples.is_empty() {
            return (Vec::new(), 0);
        }
        let mut pre = vec![0.0_f32; samples.len()];
        pre[0] = samples[0];
        for i in 1..samples.len() {
            pre[i] = samples[i] - 0.97 * samples[i - 1];
        }
        let n_fft = 512usize;
        let pad = n_fft / 2;
        let hop = 160usize;
        let win_l = 400usize;
        let win_pad = (n_fft - win_l) / 2;
        let n_bins = 257usize;
        let n_mels = 80usize;
        let padded = reflect_pad(&pre, pad);
        let t_mel = 1 + (padded.len() - n_fft) / hop;
        let mut log_mel = vec![0.0_f32; n_mels * t_mel];
        let mut frame = vec![0.0_f32; n_fft];
        let mut spec = self.r2c.make_output_vec();
        let mut scratch = self.r2c.make_scratch_vec();
        let mut power = vec![0.0_f32; n_bins];
        let guard = 5.960464477539063e-8_f32;

        for t in 0..t_mel {
            frame.fill(0.0);
            let start = t * hop;
            for i in 0..win_l {
                frame[win_pad + i] = padded[start + win_pad + i] * self.window[i];
            }
            let _ = self.r2c.process_with_scratch(&mut frame, &mut spec, &mut scratch);
            for k in 0..n_bins {
                power[k] = spec[k].re * spec[k].re + spec[k].im * spec[k].im;
            }
            for m in 0..n_mels {
                let row = &self.fb[m * n_bins..(m + 1) * n_bins];
                let mut mel_e = 0.0_f32;
                for k in 0..n_bins {
                    mel_e += row[k] * power[k];
                }
                log_mel[m * t_mel + t] = (mel_e + guard).ln();
            }
        }

        // Unbiased per-mel-bin normalization
        let denom_mean = (t_mel.max(1)) as f64;
        let denom_var = (t_mel.saturating_sub(1).max(1)) as f64;
        for m in 0..n_mels {
            let row = &mut log_mel[m * t_mel..(m + 1) * t_mel];
            let mean = (row.iter().map(|&x| x as f64).sum::<f64>() / denom_mean) as f32;
            let var = (row.iter().map(|&x| { let d = (x - mean) as f64; d * d }).sum::<f64>() / denom_var) as f32;
            let inv_std = 1.0_f32 / (var.sqrt() + 1e-5);
            for x in row.iter_mut() {
                *x = (*x - mean) * inv_std;
            }
        }
        (log_mel, t_mel)
    }
}

fn load_kirinki_vocab(model_dir: &Path) -> Result<Vec<String>, String> {
    let raw = fs::read_to_string(model_dir.join("parakeet_vocab.json"))
        .map_err(|e| format!("read parakeet_vocab.json failed: {e}"))?;
    let val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if let Some(arr) = val.as_array() {
        return Ok(arr.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect());
    }
    if let Some(obj) = val.as_object() {
        let max_id = obj.keys().filter_map(|k| k.parse::<usize>().ok()).max().unwrap_or(0);
        let mut out = vec![String::new(); max_id + 1];
        for (k, v) in obj {
            if let Ok(idx) = k.parse::<usize>() {
                out[idx] = v.as_str().unwrap_or("").to_string();
            }
        }
        return Ok(out);
    }
    Err("Invalid parakeet_vocab.json format".to_string())
}

fn detokenize_kirinki(vocab: &[String], ids: &[i32]) -> String {
    let mut joined = String::new();
    for &id in ids {
        if id >= 0 && (id as usize) < vocab.len() {
            joined.push_str(&vocab[id as usize]);
        }
    }
    let spaced = joined.replace('\u{2581}', " ");
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub struct KirinkiEngine {
    encoder: Session,
    decoder: Session,
    joint: Session,
    mel: KirinkiMel,
    vocab: Vec<String>,
}

impl KirinkiEngine {
    pub fn load(model_dir: &Path, threads: usize) -> Result<Self, String> {
        let env = ensure_ort_env()?;
        let t = threads.clamp(1, 4);
        let encoder = Session::builder(env)
            .map_err(|e| e.to_string())?
            .with_intra_threads(t)
            .map_err(|e| e.to_string())?
            .commit_from_file(model_dir.join("encoder.int8.onnx"))
            .map_err(|e| format!("Kirinki encoder load failed: {e}"))?;
        let decoder = Session::builder(env)
            .map_err(|e| e.to_string())?
            .with_intra_threads(1)
            .map_err(|e| e.to_string())?
            .commit_from_file(model_dir.join("decoder.onnx"))
            .map_err(|e| format!("Kirinki decoder load failed: {e}"))?;
        let joint = Session::builder(env)
            .map_err(|e| e.to_string())?
            .with_intra_threads(1)
            .map_err(|e| e.to_string())?
            .commit_from_file(model_dir.join("joint_decision.onnx"))
            .map_err(|e| format!("Kirinki joint load failed: {e}"))?;
        let mel = KirinkiMel::load(model_dir)?;
        let vocab = load_kirinki_vocab(model_dir)?;
        Ok(Self { encoder, decoder, joint, mel, vocab })
    }

    fn decode_chunk(&mut self, chunk: &[f32], chunk_start_sec: f32) -> Result<Vec<(i32, f32)>, String> {
        let (feats, t_mel) = self.mel.extract(chunk);
        if t_mel == 0 {
            return Ok(Vec::new());
        }
        let sig_t = Tensor::from_array(([1usize, 80, t_mel], feats)).map_err(|e| e.to_string())?;
        let len_t = Tensor::from_array(([1usize], vec![t_mel as i64])).map_err(|e| e.to_string())?;
        let enc_out = self
            .encoder
            .run(ort::inputs!["audio_signal" => sig_t, "length" => len_t])
            .map_err(|e| format!("encoder run failed: {e}"))?;

        let (enc_shape, enc_slice) = enc_out["outputs"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        let (_, enc_len_slice) = enc_out["encoded_lengths"].try_extract_tensor::<i64>().map_err(|e| e.to_string())?;
        let enc_dim = enc_shape[1] as usize;
        let enc_total_t = enc_shape[2] as usize;
        let enc_len = (enc_len_slice[0] as usize).min(enc_total_t);
        let enc_owned = enc_slice.to_vec();
        drop(enc_out);

        let mut h_state = vec![0.0_f32; KIRINKI_DECODER_HIDDEN];
        let mut c_state = vec![0.0_f32; KIRINKI_DECODER_HIDDEN];
        let mut dec_step = {
            let targets_t = Tensor::from_array(([1usize, 1], vec![KIRINKI_BLANK_ID])).map_err(|e| e.to_string())?;
            let h_t = Tensor::from_array(([1usize, 1, KIRINKI_DECODER_HIDDEN], h_state.clone())).map_err(|e| e.to_string())?;
            let c_t = Tensor::from_array(([1usize, 1, KIRINKI_DECODER_HIDDEN], c_state.clone())).map_err(|e| e.to_string())?;
            let d_out = self
                .decoder
                .run(ort::inputs!["targets" => targets_t, "h_in" => h_t, "c_in" => c_t])
                .map_err(|e| format!("decoder init failed: {e}"))?;
            let (_, d_slice) = d_out["decoder"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
            d_slice.to_vec()
        };

        let mut enc_step_buf = vec![0.0_f32; enc_dim];
        let mut tokens = Vec::new();
        let mut t = 0usize;
        let mut emitted = 0usize;

        while t < enc_len {
            for d in 0..enc_dim {
                enc_step_buf[d] = enc_owned[d * enc_total_t + t];
            }
            let e_t = Tensor::from_array(([1usize, enc_dim, 1], enc_step_buf.clone())).map_err(|e| e.to_string())?;
            let d_t = Tensor::from_array(([1usize, KIRINKI_DECODER_HIDDEN, 1], dec_step.clone())).map_err(|e| e.to_string())?;
            let j_out = self
                .joint
                .run(ort::inputs!["encoder_step" => e_t, "decoder_step" => d_t])
                .map_err(|e| format!("joint run failed: {e}"))?;
            let (_, tok_s) = j_out["token_id"].try_extract_tensor::<i32>().map_err(|e| e.to_string())?;
            let (_, dur_s) = j_out["duration"].try_extract_tensor::<i32>().map_err(|e| e.to_string())?;
            let tok = tok_s[0];
            let dur = dur_s[0];
            drop(j_out);

            if tok == KIRINKI_BLANK_ID {
                t += (dur.max(1)) as usize;
                emitted = 0;
            } else {
                tokens.push((tok, chunk_start_sec + t as f32 * 0.08));
                let targets_t = Tensor::from_array(([1usize, 1], vec![tok])).map_err(|e| e.to_string())?;
                let h_t = Tensor::from_array(([1usize, 1, KIRINKI_DECODER_HIDDEN], h_state.clone())).map_err(|e| e.to_string())?;
                let c_t = Tensor::from_array(([1usize, 1, KIRINKI_DECODER_HIDDEN], c_state.clone())).map_err(|e| e.to_string())?;
                let d_out = self
                    .decoder
                    .run(ort::inputs!["targets" => targets_t, "h_in" => h_t, "c_in" => c_t])
                    .map_err(|e| format!("decoder step failed: {e}"))?;
                let (_, d_slice) = d_out["decoder"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
                let (_, ho_slice) = d_out["h_out"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
                let (_, co_slice) = d_out["c_out"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
                dec_step = d_slice.to_vec();
                h_state = ho_slice.to_vec();
                c_state = co_slice.to_vec();

                if dur > 0 {
                    t += dur as usize;
                    emitted = 0;
                } else {
                    emitted += 1;
                    if emitted >= KIRINKI_MAX_SYMS_PER_STEP {
                        t += 1;
                        emitted = 0;
                    }
                }
            }
        }
        Ok(tokens)
    }

    pub fn transcribe(&mut self, samples: &[f32]) -> Result<String, String> {
        if samples.is_empty() {
            return Ok(String::new());
        }
        if samples.len() <= KIRINKI_MAX_SAMPLES {
            let toks: Vec<i32> = self.decode_chunk(samples, 0.0)?.into_iter().map(|(id, _)| id).collect();
            return Ok(detokenize_kirinki(&self.vocab, &toks));
        }
        let mut starts = Vec::new();
        let mut pos = 0usize;
        while pos < samples.len() {
            starts.push(pos);
            if pos + KIRINKI_MAX_SAMPLES >= samples.len() {
                break;
            }
            pos += KIRINKI_STEP_SAMPLES;
        }
        let mut all_ids = Vec::new();
        let half_overlap = 1.0_f32;
        for (idx, &start) in starts.iter().enumerate() {
            let end = (start + KIRINKI_MAX_SAMPLES).min(samples.len());
            let cs = start as f32 / SAMPLE_RATE as f32;
            let ce = end as f32 / SAMPLE_RATE as f32;
            let lo = if idx > 0 { cs + half_overlap } else { -1.0 };
            let hi = if idx + 1 < starts.len() { ce - half_overlap } else { f32::INFINITY };
            for (tid, ts) in self.decode_chunk(&samples[start..end], cs)? {
                if ts >= lo && ts < hi {
                    all_ids.push(tid);
                }
            }
        }
        Ok(detokenize_kirinki(&self.vocab, &all_ids))
    }
}

// ---------- Minko Voice Isolation (`voicelock_pit_int8.onnx`) ----------

struct MinkoStft {
    r2c: Arc<dyn RealToComplex<f32>>,
    c2r: Arc<dyn ComplexToReal<f32>>,
    window: Vec<f32>,
}

impl MinkoStft {
    fn new() -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let r2c = planner.plan_fft_forward(MINKO_N_FFT);
        let c2r = planner.plan_fft_inverse(MINKO_N_FFT);
        let window = (0..MINKO_N_FFT)
            .map(|n| 0.5 - 0.5 * (2.0 * PI * n as f32 / MINKO_N_FFT as f32).cos())
            .collect();
        Self { r2c, c2r, window }
    }

    fn stft(&self, signal: &[f32]) -> (Vec<f32>, usize) {
        let pad = MINKO_N_FFT / 2;
        let padded = reflect_pad(signal, pad);
        let n_frames = (padded.len() - MINKO_N_FFT) / MINKO_HOP + 1;
        let mut out = vec![0.0_f32; 2 * MINKO_BINS * n_frames];
        let mut frame = vec![0.0_f32; MINKO_N_FFT];
        let mut spec = self.r2c.make_output_vec();
        let mut scratch = self.r2c.make_scratch_vec();

        for t in 0..n_frames {
            let start = t * MINKO_HOP;
            for i in 0..MINKO_N_FFT {
                frame[i] = padded[start + i] * self.window[i];
            }
            let _ = self.r2c.process_with_scratch(&mut frame, &mut spec, &mut scratch);
            for f in 0..MINKO_BINS {
                out[f * n_frames + t] = spec[f].re;
                out[MINKO_BINS * n_frames + f * n_frames + t] = spec[f].im;
            }
        }
        (out, n_frames)
    }

    fn istft(&self, spec: &[f32], n_frames: usize, signal_len: usize) -> Vec<f32> {
        let pad = MINKO_N_FFT / 2;
        let total = (n_frames - 1) * MINKO_HOP + MINKO_N_FFT;
        let mut acc = vec![0.0_f32; total];
        let mut norm = vec![0.0_f32; total];
        let mut cspec = self.c2r.make_input_vec();
        let mut frame = self.c2r.make_output_vec();
        let mut scratch = self.c2r.make_scratch_vec();
        let inv_n = 1.0_f32 / MINKO_N_FFT as f32;

        for t in 0..n_frames {
            for f in 0..MINKO_BINS {
                cspec[f].re = spec[f * n_frames + t];
                cspec[f].im = if f == 0 || f == MINKO_BINS - 1 { 0.0 } else { spec[MINKO_BINS * n_frames + f * n_frames + t] };
            }
            let _ = self.c2r.process_with_scratch(&mut cspec, &mut frame, &mut scratch);
            let start = t * MINKO_HOP;
            for i in 0..MINKO_N_FFT {
                let w = self.window[i];
                acc[start + i] += frame[i] * inv_n * w;
                norm[start + i] += w * w;
            }
        }
        let end = (pad + signal_len).min(total);
        (pad..end).map(|i| if norm[i] > 1e-8 { acc[i] / norm[i] } else { 0.0 }).collect()
    }
}

pub fn bench_minko(model_path: &Path, audio: &[f32], threads: usize) -> Result<(f32, f32, usize, f32), String> {
    let env = ensure_ort_env()?;
    let mut sess = Session::builder(env)
        .map_err(|e| e.to_string())?
        .with_intra_threads(threads.clamp(1, 4))
        .map_err(|e| e.to_string())?
        .commit_from_file(model_path)
        .map_err(|e| format!("Minko model load failed: {e}"))?;
    let stft = MinkoStft::new();
    let t0 = Instant::now();
    let mut windows = 0usize;
    let mut last_stem_rms = 0.0_f32;
    let mut pos = 0usize;
    while pos < audio.len() {
        let mut win = vec![0.0_f32; MINKO_WINDOW_SAMPLES];
        let take = (audio.len() - pos).min(MINKO_WINDOW_SAMPLES);
        win[..take].copy_from_slice(&audio[pos..pos + take]);
        let (spec, n_frames) = stft.stft(&win);
        if n_frames != MINKO_FRAMES {
            return Err(format!("Expected {MINKO_FRAMES} frames, got {n_frames}"));
        }
        let inp = Tensor::from_array(([1usize, 2, MINKO_BINS, MINKO_FRAMES], spec)).map_err(|e| e.to_string())?;
        let outs = sess.run(ort::inputs!["mix_spec" => inp]).map_err(|e| format!("Minko run failed: {e}"))?;
        let (_, s0) = outs["stem0_spec"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        let wav0 = stft.istft(s0, n_frames, MINKO_WINDOW_SAMPLES);
        let rms = (wav0.iter().map(|x| x * x).sum::<f32>() / wav0.len().max(1) as f32).sqrt();
        last_stem_rms = rms;
        windows += 1;
        pos += MINKO_WINDOW_SAMPLES;
    }
    let elapsed_s = t0.elapsed().as_secs_f32();
    let dur_s = audio.len() as f32 / SAMPLE_RATE as f32;
    let rtf = if dur_s > 0.0 { elapsed_s / dur_s } else { 0.0 };
    Ok((elapsed_s, rtf, windows, last_stem_rms))
}

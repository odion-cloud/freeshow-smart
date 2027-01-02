use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f32::consts::PI;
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

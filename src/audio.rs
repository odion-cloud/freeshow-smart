use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use std::f32::consts::PI;
use std::sync::mpsc::SyncSender;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
const FIR_HALF_TAPS: usize = 12; // 25-tap Hann windowed-sinc low-pass FIR filter
const CHUNK_SAMPLES: usize = 640; // 40ms frames matching TinyASR session::FR

pub struct AudioInputHandle {
    pub _stream: Stream,
    pub device_name: String,
    pub input_rate: u32,
}

/// 25-tap Hann windowed-sinc FIR low-pass anti-aliasing resampler to 16 kHz mono f32.
pub struct HannFirResampler {
    needs_resample: bool,
    step_ratio: f64,
    kernel: Vec<f32>,
    history: Vec<f32>,
    phase: f64,
}

impl HannFirResampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        if input_rate == output_rate {
            return Self {
                needs_resample: false,
                step_ratio: 1.0,
                kernel: Vec::new(),
                history: Vec::new(),
                phase: 0.0,
            };
        }
        let size = FIR_HALF_TAPS * 2 + 1;
        let cutoff = (output_rate as f32 * 0.45).min(input_rate as f32 * 0.45) / input_rate as f32;
        let mut kernel = vec![0.0f32; size];
        let mut sum = 0.0f32;
        for (i, slot) in kernel.iter_mut().enumerate() {
            let n = i as isize - FIR_HALF_TAPS as isize;
            let sinc = if n == 0 {
                2.0 * cutoff
            } else {
                let x = PI * n as f32;
                (2.0 * cutoff * x).sin() / x
            };
            let win = 0.5 * (1.0 - (2.0 * PI * i as f32 / (size - 1) as f32).cos());
            let val = sinc * win;
            *slot = val;
            sum += val;
        }
        if sum > 0.0 {
            for v in &mut kernel {
                *v /= sum;
            }
        }
        Self {
            needs_resample: true,
            step_ratio: input_rate as f64 / output_rate as f64,
            kernel,
            history: Vec::with_capacity(size + 2048),
            phase: FIR_HALF_TAPS as f64,
        }
    }

    pub fn process(&mut self, mono_input: &[f32], out: &mut Vec<f32>) {
        if !self.needs_resample {
            out.extend_from_slice(mono_input);
            return;
        }
        self.history.extend_from_slice(mono_input);
        if self.history.len() <= FIR_HALF_TAPS * 2 + 1 {
            return;
        }
        let limit = (self.history.len() - FIR_HALF_TAPS - 1) as f64;
        let klen = self.kernel.len();
        while self.phase < limit {
            let idx0 = self.phase.floor() as usize;
            let frac = (self.phase - idx0 as f64) as f32;
            if idx0 >= FIR_HALF_TAPS {
                let base = idx0 - FIR_HALF_TAPS;
                let mut s0 = 0.0f32;
                let mut s1 = 0.0f32;
                for k in 0..klen {
                    let w = self.kernel[k];
                    s0 += self.history[base + k] * w;
                    s1 += self.history[base + k + 1] * w;
                }
                out.push(s0 + (s1 - s0) * frac);
            }
            self.phase += self.step_ratio;
        }
        let consume = (self.phase.floor() as usize).saturating_sub(FIR_HALF_TAPS);
        if consume > 0 && consume <= self.history.len() {
            self.history.drain(0..consume);
            self.phase -= consume as f64;
        }
    }
}

pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    devices.filter_map(|d| d.name().ok()).collect()
}

pub fn start_mic_capture(
    preferred_name: &str,
    tx: SyncSender<Vec<f32>>,
) -> Result<AudioInputHandle, String> {
    let host = cpal::default_host();
    let device = if !preferred_name.trim().is_empty() {
        let needle = preferred_name.trim().to_lowercase();
        host.input_devices()
            .ok()
            .and_then(|mut iter| {
                iter.find(|d| {
                    d.name()
                        .map(|n| n.to_lowercase().contains(&needle))
                        .unwrap_or(false)
                })
            })
            .or_else(|| host.default_input_device())
    } else {
        host.default_input_device()
    }
    .ok_or_else(|| "No audio input microphone found".to_string())?;

    let device_name = device.name().unwrap_or_else(|_| "Default Mic".to_string());
    let supported = device
        .default_input_config()
        .map_err(|e| format!("Failed to query mic config: {e}"))?;
    let input_rate = supported.sample_rate().0;
    let channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let mut resampler = HannFirResampler::new(input_rate, TARGET_SAMPLE_RATE);
    let mut mono_buf: Vec<f32> = Vec::with_capacity(2048);
    let mut out_16k: Vec<f32> = Vec::with_capacity(1024);
    let mut carry: Vec<f32> = Vec::with_capacity(CHUNK_SAMPLES * 2);

    fn forward_mono(
        mono: &[f32],
        resampler: &mut HannFirResampler,
        out_16k: &mut Vec<f32>,
        carry: &mut Vec<f32>,
        tx: &SyncSender<Vec<f32>>,
    ) {
        out_16k.clear();
        resampler.process(mono, out_16k);
        carry.extend_from_slice(out_16k);
        while carry.len() >= CHUNK_SAMPLES {
            let frame: Vec<f32> = carry.drain(0..CHUNK_SAMPLES).collect();
            // Non-blocking bounded live-head drop: if STT thread falls behind >0.8s, drop stale frame immediately
            let _ = tx.try_send(frame);
        }
    }

    let err_fn = |err| eprintln!("[Audio] Input stream error: {err}");

    let stream = match sample_format {
        SampleFormat::F32 => device.build_input_stream(
            &config,
            move |data: &[f32], _| {
                mono_buf.clear();
                for frame in data.chunks(channels.max(1)) {
                    let sum: f32 = frame.iter().copied().sum();
                    mono_buf.push((sum / frame.len().max(1) as f32).clamp(-1.0, 1.0));
                }
                forward_mono(&mono_buf, &mut resampler, &mut out_16k, &mut carry, &tx);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _| {
                mono_buf.clear();
                for frame in data.chunks(channels.max(1)) {
                    let sum: f32 = frame.iter().map(|&s| s as f32 / 32768.0).sum();
                    mono_buf.push((sum / frame.len().max(1) as f32).clamp(-1.0, 1.0));
                }
                forward_mono(&mono_buf, &mut resampler, &mut out_16k, &mut carry, &tx);
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _| {
                mono_buf.clear();
                for frame in data.chunks(channels.max(1)) {
                    let sum: f32 = frame.iter().map(|&s| (s as f32 - 32768.0) / 32768.0).sum();
                    mono_buf.push((sum / frame.len().max(1) as f32).clamp(-1.0, 1.0));
                }
                forward_mono(&mono_buf, &mut resampler, &mut out_16k, &mut carry, &tx);
            },
            err_fn,
            None,
        ),
        other => return Err(format!("Unsupported microphone sample format: {other:?}")),
    }
    .map_err(|e| format!("Failed to build input stream: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("Failed to start mic stream: {e}"))?;

    Ok(AudioInputHandle {
        _stream: stream,
        device_name,
        input_rate,
    })
}

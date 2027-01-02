use regex::Regex;
use std::collections::VecDeque;
use std::sync::OnceLock;

pub const SAMPLE_RATE: usize = 16_000;
pub const SEGMENTER_FRAME_SAMPLES: usize = 480; // 30ms @ 16 kHz

pub fn frame_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sq: f32 = samples.iter().map(|s| s * s).sum();
    (sq / samples.len() as f32).sqrt()
}

pub fn int16_le_to_f32(bytes: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for c in bytes.chunks_exact(2) {
        let s = i16::from_le_bytes([c[0], c[1]]);
        out.push(s as f32 / 32768.0);
    }
    out
}

pub fn normalize_quiet_audio(samples: &[f32], target_rms: f32, min_rms: f32, max_gain: f32) -> Vec<f32> {
    let rms = frame_rms(samples);
    if rms < min_rms || rms >= target_rms {
        return samples.to_vec();
    }
    let gain = (target_rms / rms).min(max_gain);
    samples.iter().map(|&s| (s * gain).clamp(-0.98, 0.98)).collect()
}

/// Exact detokenizer matching BananaPeelLabs/peel-listen-1 peel_listen.py `_tidy()`.
pub fn detokenize_peel_text(raw: &str) -> String {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"(<[^<> ]+>)").unwrap());
    let spaced = tag_re.replace_all(raw, " $1 ");
    let mut out: Vec<String> = Vec::new();
    for w in spaced.split_whitespace() {
        match w {
            "<cap>" => {
                if let Some(last) = out.last_mut() {
                    if let Some((idx, ch)) = last.char_indices().find(|(_, c)| c.is_ascii_lowercase()) {
                        let up = ch.to_ascii_uppercase().to_string();
                        last.replace_range(idx..idx + ch.len_utf8(), &up);
                    }
                }
            }
            "<upp>" => {
                if let Some(last) = out.last_mut() {
                    *last = last.to_uppercase();
                }
            }
            "<.>" | "<,>" | "<?>" | "<!>" => {
                if let Some(last) = out.last_mut() {
                    last.push(w.chars().nth(1).unwrap());
                }
            }
            "<unk>" => {}
            other => out.push(other.to_string()),
        }
    }
    out.join(" ")
}

/// Detects degenerate repeating tail phrases (length 2..8 words repeated >= 4 times at end).
pub fn find_repeated_tail(text: &str) -> Option<usize> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() < 8 {
        return None;
    }
    for n in 2..=8 {
        let mut reps = 1usize;
        let mut end = words.len();
        while end >= n * 2 {
            let a = &words[end - n..end];
            let b = &words[end - 2 * n..end - n];
            let same = a.iter().zip(b.iter()).all(|(x, y)| {
                x.trim_matches(|c: char| !c.is_alphanumeric())
                    .eq_ignore_ascii_case(y.trim_matches(|c: char| !c.is_alphanumeric()))
            });
            if same {
                reps += 1;
                end -= n;
            } else {
                break;
            }
        }
        if reps >= 4 {
            let keep_words = end;
            if keep_words < words.len() {
                let mut byte_idx = 0usize;
                let mut count = 0usize;
                for (i, ch) in text.char_indices() {
                    if !ch.is_whitespace() && (i == 0 || text[..i].ends_with(char::is_whitespace)) {
                        count += 1;
                        if count == keep_words + 1 {
                            byte_idx = i;
                            break;
                        }
                    }
                }
                if byte_idx > 0 {
                    return Some(byte_idx);
                }
            }
        }
    }
    None
}

pub fn filter_hallucinations(text: &str, strict_en: bool, duration_ms: u64, low_rms: bool) -> String {
    let mut s = text.trim().to_string();
    if s.is_empty() {
        return String::new();
    }
    if let Some(cut) = find_repeated_tail(&s) {
        s = s[..cut].trim().to_string();
    }
    // Collapse 3+ repeated alphabetic letters from CTC spikes ("collllsions" -> "collsions")
    static REP_CHAR_RE: OnceLock<Regex> = OnceLock::new();
    let _ = REP_CHAR_RE; // Handled manually without regex backreference
    let mut collapsed = String::with_capacity(s.len());
    let mut prev_c = '\0';
    let mut run = 0usize;
    for ch in s.chars() {
        if ch.is_ascii_alphabetic() && ch.to_ascii_lowercase() == prev_c {
            run += 1;
            if run <= 2 {
                collapsed.push(ch);
            }
        } else {
            prev_c = if ch.is_ascii_alphabetic() { ch.to_ascii_lowercase() } else { '\0' };
            run = 1;
            collapsed.push(ch);
        }
    }
    s = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");

    if strict_en {
        let letters: usize = s.chars().filter(|c| c.is_alphabetic()).count();
        let non_ascii_letters: usize = s.chars().filter(|c| c.is_alphabetic() && !c.is_ascii()).count();
        if letters >= 3 && non_ascii_letters * 2 >= letters {
            return String::new();
        }
    }

    let lower = s.to_ascii_lowercase();
    let known_junk = ["thank you for watching", "thanks for watching", "subtitles by", "blank_audio", "[blank_audio]"];
    if (low_rms || duration_ms < 2200) && known_junk.iter().any(|j| lower == *j || lower.starts_with(j)) {
        return String::new();
    }
    s
}

pub struct SegmentedUtterance {
    pub audio: Vec<f32>,
    pub start_sample: u64,
    pub end_sample: u64,
    pub forced: bool,
    pub low_rms: bool,
    pub speech_frames: usize,
}

/// Native Rust port of EarshotLiveSegmenter (energy/adaptive-floor VAD with pre-roll & max-segment split).
pub struct LiveSegmenter {
    max_segment_samples: usize,
    pre_roll_frames: usize,
    trailing_silence_frames: usize,
    min_speech_frames: usize,
    pending: Vec<f32>,
    pre_roll: VecDeque<Vec<f32>>,
    current: Vec<f32>,
    current_start_sample: u64,
    total_samples: u64,
    speaking: bool,
    speech_frames: usize,
    silence_frames: usize,
    sq_sum: f64,
    noise_floor: f32,
}

impl LiveSegmenter {
    pub fn new(max_segment_samples: usize) -> Self {
        Self::with_timings(max_segment_samples, 16, 12)
    }

    pub fn with_timings(
        max_segment_samples: usize,
        pre_roll_frames: usize,
        trailing_silence_frames: usize,
    ) -> Self {
        Self {
            max_segment_samples,
            pre_roll_frames,
            trailing_silence_frames,
            min_speech_frames: 8, // ~240ms min speech (rejects clicks)
            pending: Vec::new(),
            pre_roll: VecDeque::new(),
            current: Vec::new(),
            current_start_sample: 0,
            total_samples: 0,
            speaking: false,
            speech_frames: 0,
            silence_frames: 0,
            sq_sum: 0.0,
            noise_floor: 0.002,
        }
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    pub fn speech_frames(&self) -> usize {
        self.speech_frames
    }

    pub fn current_start_sample(&self) -> u64 {
        self.current_start_sample
    }

    pub fn current_audio(&self) -> &[f32] {
        &self.current
    }

    pub fn current_duration_ms(&self) -> u64 {
        (self.current.len() as u64 * 1000) / SAMPLE_RATE as u64
    }

    pub fn feed(&mut self, samples: &[f32]) -> Vec<SegmentedUtterance> {
        self.pending.extend_from_slice(samples);
        let mut out = Vec::new();
        while self.pending.len() >= SEGMENTER_FRAME_SAMPLES {
            let frame: Vec<f32> = self.pending.drain(..SEGMENTER_FRAME_SAMPLES).collect();
            let rms = frame_rms(&frame);
            let frame_start = self.total_samples;
            self.total_samples += frame.len() as u64;

            let threshold = (self.noise_floor * 3.0).clamp(0.0085, 0.032);
            let active = rms >= threshold;

            if !self.speaking {
                if !active {
                    self.noise_floor = 0.96 * self.noise_floor + 0.04 * rms.min(0.02);
                    self.pre_roll.push_back(frame);
                    while self.pre_roll.len() > self.pre_roll_frames {
                        self.pre_roll.pop_front();
                    }
                } else {
                    self.speaking = true;
                    self.speech_frames = 1;
                    self.silence_frames = 0;
                    self.sq_sum = (rms as f64) * (rms as f64) * frame.len() as f64;
                    let pre_samples: usize = self.pre_roll.iter().map(|f| f.len()).sum();
                    self.current_start_sample = frame_start.saturating_sub(pre_samples as u64);
                    self.current.clear();
                    for pf in self.pre_roll.drain(..) {
                        self.current.extend_from_slice(&pf);
                    }
                    self.current.extend_from_slice(&frame);
                }
            } else {
                self.current.extend_from_slice(&frame);
                self.sq_sum += (rms as f64) * (rms as f64) * frame.len() as f64;
                if active {
                    self.speech_frames += 1;
                    self.silence_frames = 0;
                } else {
                    self.silence_frames += 1;
                }

                if self.current.len() >= self.max_segment_samples {
                    let avg_rms = (self.sq_sum / self.current.len().max(1) as f64).sqrt() as f32;
                    out.push(SegmentedUtterance {
                        audio: std::mem::take(&mut self.current),
                        start_sample: self.current_start_sample,
                        end_sample: self.total_samples,
                        forced: true,
                        low_rms: avg_rms < 0.014,
                        speech_frames: self.speech_frames,
                    });
                    self.current_start_sample = self.total_samples;
                    self.silence_frames = 0;
                    self.speech_frames = 0;
                    self.sq_sum = 0.0;
                } else if self.silence_frames >= self.trailing_silence_frames {
                    if self.speech_frames >= self.min_speech_frames {
                        let avg_rms = (self.sq_sum / self.current.len().max(1) as f64).sqrt() as f32;
                        out.push(SegmentedUtterance {
                            audio: std::mem::take(&mut self.current),
                            start_sample: self.current_start_sample,
                            end_sample: self.total_samples,
                            forced: false,
                            low_rms: avg_rms < 0.014,
                            speech_frames: self.speech_frames,
                        });
                    } else {
                        self.current.clear();
                    }
                    self.speaking = false;
                    self.speech_frames = 0;
                    self.silence_frames = 0;
                    self.sq_sum = 0.0;
                }
            }
        }
        out
    }

    pub fn flush(&mut self) -> Option<SegmentedUtterance> {
        if !self.pending.is_empty() && self.speaking {
            self.current.append(&mut self.pending);
        } else {
            self.pending.clear();
        }
        let had = self.speaking && self.speech_frames >= 4 && self.current.len() >= SAMPLE_RATE / 4;
        let sf = self.speech_frames;
        self.speaking = false;
        self.speech_frames = 0;
        self.silence_frames = 0;
        self.pre_roll.clear();
        if had {
            let avg_rms = (self.sq_sum / self.current.len().max(1) as f64).sqrt() as f32;
            self.sq_sum = 0.0;
            Some(SegmentedUtterance {
                audio: std::mem::take(&mut self.current),
                start_sample: self.current_start_sample,
                end_sample: self.total_samples,
                forced: false,
                low_rms: avg_rms < 0.014,
                speech_frames: sf,
            })
        } else {
            self.current.clear();
            self.sq_sum = 0.0;
            None
        }
    }

    pub fn reset(&mut self) {
        self.pending.clear();
        self.pending.shrink_to(0);
        self.pre_roll.clear();
        self.pre_roll.shrink_to(0);
        self.current.clear();
        self.current.shrink_to(0);
        self.speaking = false;
        self.speech_frames = 0;
        self.silence_frames = 0;
        self.sq_sum = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detokenizes_peel_markers_cleanly() {
        assert_eq!(
            detokenize_peel_text("see<cap><,> be grateful<.> am<cap> i<cap> talking<?>"),
            "See, be grateful. Am I talking?"
        );
        assert_eq!(
            detokenize_peel_text("god<cap> bless kjv<upp><.> <unk> amen<cap><!>"),
            "God bless KJV. Amen!"
        );
    }

    #[test]
    fn removes_repeated_tail_loop() {
        let txt = "he said the king of the king of the king of the king of the king of";
        let cut = find_repeated_tail(txt).expect("should detect loop");
        assert_eq!(txt[..cut].trim(), "he said the king of");
    }

    #[test]
    fn segmenter_commits_after_silence_and_rejects_clicks() {
        let mut seg = LiveSegmenter::new(SAMPLE_RATE * 4);
        assert!(seg.feed(&vec![0.0004; SEGMENTER_FRAME_SAMPLES * 10]).is_empty());
        // Short click (3 frames = 90ms) should be ignored
        assert!(seg.feed(&vec![0.1; SEGMENTER_FRAME_SAMPLES * 3]).is_empty());
        assert!(seg.feed(&vec![0.0004; SEGMENTER_FRAME_SAMPLES * 20]).is_empty());
        // Real speech (30 frames = 900ms) + silence commits 1 utterance
        assert!(seg.feed(&vec![0.09; SEGMENTER_FRAME_SAMPLES * 30]).is_empty());
        let done = seg.feed(&vec![0.0004; SEGMENTER_FRAME_SAMPLES * 18]);
        assert_eq!(done.len(), 1);
        assert!(!done[0].forced);
    }
}

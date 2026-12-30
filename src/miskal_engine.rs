//! Optimized native Rust driver for Freya STT Nano Miskal (`miskal-en` / `miskal-en-lm`).
//! Uses vendored pure-Rust `lct-engine` (Apache-2.0, zero ONNX/DLL dependencies, <40 MB RAM).
//!
//! Optimizations for live church sermons:
//! 1. Dual-pass adaptive decoding:
//!    - Live partials: 4-loop greedy RNN-T (no LM, single pass) — ultra-fast streaming updates.
//!    - Finals: single-offset 8-loop beam-4 ternary-LM fusion (4-5x faster than default 3-offset beam-8)
//!      with automatic fallback to 6-loop beam-2 whenever EWMA RTF exceeds 0.25.
//! 2. Sparse inter-loop CTC feedback skip (`fb_skip = 1e-4`) and fastest 2-bit unpacked INT8 SIMD kernel (`tight = false`).
//! 3. Church-friendly capitalization & punctuation post-processing (Miskal emits lowercase words only).

use lct_engine::lmdec::LmOpts;
use lct_engine::model::{Kernel, Model};
use lct_engine::spm::Spm;
use lct_engine::tlm::Tlm;
use lct_engine::{decode_ids, Decoder, Opts};
use std::path::Path;

pub struct MiskalEngine {
    model: Model,
    spm: Spm,
}

impl MiskalEngine {
    pub fn load(model_dir: &Path, threads: usize) -> Result<Self, String> {
        let fry_path = model_dir.join("miskal-en.fry");
        let spm_path = model_dir.join("spm-en-1024-v1.model");
        let tlm_path = model_dir.join("miskal-en-lm.tlm");

        if !fry_path.is_file() {
            return Err(format!("Missing Miskal model file: {}", fry_path.display()));
        }
        if !spm_path.is_file() {
            return Err(format!("Missing Miskal tokenizer file: {}", spm_path.display()));
        }

        lct_engine::kernels::set_threads(threads.clamp(1, 2));
        lct_engine::kernels::set_tight(false);

        let mut model = Model::load_with(&fry_path.to_string_lossy(), Kernel::Int8, false)?;
        model.fb_skip = 1e-4;

        if tlm_path.is_file() {
            match Tlm::read(&tlm_path.to_string_lossy(), Kernel::Int8) {
                Ok(lm) if lm.cfg.vocab == model.cfg.vocab_size => {
                    model.xlm = Some(lm);
                }
                Ok(lm) => {
                    eprintln!(
                        "[Miskal] Skipping LM: vocab mismatch ({} != {})",
                        lm.cfg.vocab, model.cfg.vocab_size
                    );
                }
                Err(e) => {
                    eprintln!("[Miskal] Skipping optional LM ({e})");
                }
            }
        }

        let spm = Spm::load(&spm_path.to_string_lossy())?;
        Ok(Self { model, spm })
    }

    pub fn has_lm(&self) -> bool {
        self.model.xlm.is_some()
    }

    /// Ultra-fast 4-loop greedy RNN-T pass (no LM, single pass) for low-latency live streaming partials.
    pub fn transcribe_partial(&self, audio: &[f32]) -> Result<String, String> {
        if audio.len() < 1600 {
            return Ok(String::new());
        }
        let opts = Opts {
            loops: 4,
            decoder: Decoder::RnntGreedy,
            blank_bias: -0.25,
            max_sym: 3,
            lm: None,
        };
        let ids = decode_ids(&self.model, audio, &opts, None);
        let raw = self.spm.decode(&ids);
        Ok(format_miskal_text(&raw, false))
    }

    /// Optimized final pass: single-offset 8-loop beam-4 ternary-LM fusion (or 6-loop beam-2 in fast_mode).
    pub fn transcribe_final(&self, audio: &[f32], fast_mode: bool) -> Result<String, String> {
        if audio.len() < 1600 {
            return Ok(String::new());
        }
        let opts = if self.model.xlm.is_some() {
            Opts {
                loops: if fast_mode { 6 } else { 8 },
                decoder: Decoder::RnntGreedy,
                blank_bias: -0.5,
                max_sym: 3,
                lm: Some(LmOpts {
                    loops: if fast_mode { 6 } else { 8 },
                    beam: if fast_mode { 2 } else { 4 },
                    blank_bias: -0.5,
                    ctc_weight: 0.5,
                    lm_weight: 0.3,
                    ins_bonus: 1.0,
                    offsets: vec![0],
                    rms_db: -20.0,
                }),
            }
        } else {
            Opts {
                loops: if fast_mode { 6 } else { 8 },
                decoder: Decoder::RnntGreedy,
                blank_bias: -0.25,
                max_sym: 3,
                lm: None,
            }
        };
        let ids = decode_ids(&self.model, audio, &opts, None);
        let raw = self.spm.decode(&ids);
        Ok(format_miskal_text(&raw, true))
    }

    #[allow(dead_code)]
    pub fn transcribe_benchmark(&self, audio: &[f32], preset_3offset: bool) -> Result<String, String> {
        if !preset_3offset {
            return self.transcribe_final(audio, false);
        }
        let opts = Opts {
            loops: 8,
            decoder: Decoder::RnntGreedy,
            blank_bias: -0.5,
            max_sym: 3,
            lm: Some(LmOpts::en()),
        };
        let ids = decode_ids(&self.model, audio, &opts, None);
        let raw = self.spm.decode(&ids);
        Ok(format_miskal_text(&raw, true))
    }
}

const SACRED_AND_BIBLE_WORDS: &[(&str, &str)] = &[
    ("god", "God"),
    ("god's", "God's"),
    ("lord", "Lord"),
    ("lord's", "Lord's"),
    ("jesus", "Jesus"),
    ("christ", "Christ"),
    ("bible", "Bible"),
    ("psalm", "Psalm"),
    ("psalms", "Psalms"),
    ("genesis", "Genesis"),
    ("exodus", "Exodus"),
    ("leviticus", "Leviticus"),
    ("deuteronomy", "Deuteronomy"),
    ("proverbs", "Proverbs"),
    ("ecclesiastes", "Ecclesiastes"),
    ("isaiah", "Isaiah"),
    ("jeremiah", "Jeremiah"),
    ("ezekiel", "Ezekiel"),
    ("daniel", "Daniel"),
    ("matthew", "Matthew"),
    ("mark", "Mark"),
    ("luke", "Luke"),
    ("john", "John"),
    ("acts", "Acts"),
    ("romans", "Romans"),
    ("corinthians", "Corinthians"),
    ("galatians", "Galatians"),
    ("ephesians", "Ephesians"),
    ("philippians", "Philippians"),
    ("colossians", "Colossians"),
    ("thessalonians", "Thessalonians"),
    ("timothy", "Timothy"),
    ("titus", "Titus"),
    ("hebrews", "Hebrews"),
    ("james", "James"),
    ("peter", "Peter"),
    ("paul", "Paul"),
    ("revelation", "Revelation"),
    ("amen", "Amen"),
    ("hallelujah", "Hallelujah"),
    ("i", "I"),
    ("i'm", "I'm"),
    ("i've", "I've"),
    ("i'll", "I'll"),
    ("i'd", "I'd"),
];

pub fn format_miskal_text(raw: &str, is_final: bool) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut words_out = Vec::new();
    for (idx, tok) in trimmed.split_whitespace().enumerate() {
        let lower = tok.to_lowercase();
        let mapped = SACRED_AND_BIBLE_WORDS
            .iter()
            .find(|(k, _)| *k == lower.as_str())
            .map(|(_, v)| (*v).to_string())
            .unwrap_or_else(|| tok.to_string());

        let final_tok = if idx == 0 {
            let mut chars = mapped.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => mapped,
            }
        } else {
            mapped
        };
        words_out.push(final_tok);
    }

    let mut out = words_out.join(" ");
    if is_final && !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_miskal_lowercase_output_for_church_display() {
        assert_eq!(
            format_miskal_text("bless the lord o my soul i will praise god in psalm one hundred three", true),
            "Bless the Lord o my soul I will praise God in Psalm one hundred three."
        );
        assert_eq!(
            format_miskal_text("i'm reading first peter and jesus said amen", false),
            "I'm reading first Peter and Jesus said Amen"
        );
        assert_eq!(format_miskal_text("   ", true), "");
    }
}

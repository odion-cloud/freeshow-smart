use chrono::Local;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tinyasr::{Event, Models, Options, Session, Word};

use crate::config::DaemonConfig;

const DEFAULT_BIAS_PHRASES: &[&str] = &[
    "1 Peter",
    "2 Peter",
    "1 Corinthians",
    "2 Corinthians",
    "1 Thessalonians",
    "2 Thessalonians",
    "1 Timothy",
    "2 Timothy",
    "1 Chronicles",
    "2 Chronicles",
    "Deuteronomy",
    "Ecclesiastes",
    "Philippians",
    "Colossians",
    "Galatians",
    "Ephesians",
    "Habakkuk",
    "Zephaniah",
    "Zechariah",
    "Malachi",
    "Nehemiah",
    "Leviticus",
    "Lamentations",
    "Revelation",
    "Psalm",
    "Proverbs",
    "verse fifteen",
    "verse fourteen",
];

pub fn join_words(words: &[Word]) -> String {
    let mut out = String::new();
    for w in words {
        if w.text.is_empty() {
            continue;
        }
        if w.text == "\n" || w.text == "\n\n" {
            out.push(' ');
            continue;
        }
        if !out.is_empty() && !w.join {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out.trim().to_string()
}

pub fn load_tinyasr_models(model_dir: &str, threads: usize) -> Result<Models, String> {
    let dir = Path::new(model_dir);
    let tzf = if dir.join("spark-en.tzf").is_file() {
        dir.join("spark-en.tzf")
    } else {
        dir.join("en-ru-uk.tzf")
    };
    let vad = if dir.join("silero_vad.onnx").is_file() {
        dir.join("silero_vad.onnx")
    } else {
        crate::config::default_bin_dir().join("stt-models/tinyasr-en/silero_vad.onnx")
    };
    if !tzf.exists() {
        return Err(format!("Missing TinyASR model file: {}", tzf.display()));
    }
    if !vad.exists() {
        return Err(format!("Missing Silero VAD file: {}", vad.display()));
    }
    let mut models = Models::load_file(&tzf, &vad).map_err(|e| format!("TinyASR load error: {e}"))?;
    models.set_threads(threads.clamp(1, 4));
    Ok(models)
}

pub fn build_context_phrases(custom: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in custom.iter().take(8) {
        let t = p.trim();
        if t.len() >= 3 && t.len() <= 36 {
            out.push(t.to_string());
        }
    }
    for &p in DEFAULT_BIAS_PHRASES {
        if out.len() >= 32 {
            break;
        }
        if !out.iter().any(|x| x.eq_ignore_ascii_case(p)) {
            out.push(p.to_string());
        }
    }
    out
}

pub fn open_tinyasr_session<'m>(
    models: &'m Models,
    cfg: &DaemonConfig,
) -> Result<Session<'m>, String> {
    // low_cpu=true uses fast greedy (beam=1) for mid-sentence refreshes while keeping full beam on sentence-end finals (~6.7x RT)
    open_tinyasr_session_with_mode(models, cfg, true, cfg.beam.clamp(1, 2))
}

pub fn open_tinyasr_session_with_mode<'m>(
    models: &'m Models,
    cfg: &DaemonConfig,
    low_cpu: bool,
    beam: usize,
) -> Result<Session<'m>, String> {
    let t_start = Instant::now();
    let mut s = Session::new(
        models,
        &cfg.language,
        Options {
            clock: Some(Box::new(move || t_start.elapsed().as_secs_f64())),
            decode_rtf: 0.08,
            beam: beam.clamp(1, 2),
            low_cpu,
        },
    )?;
    let phrases = build_context_phrases(&cfg.custom_keyterms);
    let refs: Vec<&str> = phrases.iter().map(String::as_str).collect();
    if !refs.is_empty() {
        s.set_context_phrases(&refs, 1.35);
    }
    Ok(s)
}

/// Bounded in-RAM ring + daily append-only `.txt` log on disk (zero unbounded RAM growth).
pub struct TranscriptLog {
    words_ring: VecDeque<String>,
    max_words: usize,
    notes_dir: PathBuf,
    write_disk: bool,
    pub partial: String,
    pub total_words: usize,
}

impl TranscriptLog {
    pub fn new(notes_dir: &str, max_words: usize) -> Self {
        let dir = PathBuf::from(notes_dir);
        let _ = fs::create_dir_all(&dir);
        Self {
            words_ring: VecDeque::with_capacity(max_words + 16),
            max_words: max_words.max(30),
            notes_dir: dir,
            write_disk: true,
            partial: String::new(),
            total_words: 0,
        }
    }

    pub fn set_write_disk(&mut self, enabled: bool) {
        self.write_disk = enabled;
    }

    pub fn push_final(&mut self, line: &str) {
        let clean = line.trim();
        if clean.is_empty() {
            return;
        }
        for w in clean.split_whitespace() {
            self.words_ring.push_back(w.to_string());
            self.total_words += 1;
            while self.words_ring.len() > self.max_words {
                self.words_ring.pop_front();
            }
        }
        self.partial.clear();

        if !self.write_disk {
            return;
        }
        // Append straight to Documents\FreeShow\Notes\YYYY-MM-DD_Live_Transcript.txt
        let stamp = Local::now().format("%Y-%m-%d").to_string();
        let file = self.notes_dir.join(format!("{stamp}_Live_Transcript.txt"));
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(file) {
            let _ = writeln!(f, "{clean}");
        }
    }

    pub fn finalized_text(&self) -> String {
        let mut s = String::new();
        for (i, w) in self.words_ring.iter().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            s.push_str(w);
        }
        s
    }

    pub fn clear(&mut self) {
        self.words_ring.clear();
        self.partial.clear();
        self.total_words = 0;
    }
}

pub struct SessionHygiene {
    created_at: Instant,
    last_speech_at: Instant,
    utterance_started_at: Option<Instant>,
}

impl SessionHygiene {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            created_at: now,
            last_speech_at: now,
            utterance_started_at: None,
        }
    }

    pub fn mark_speech(&mut self) {
        let now = Instant::now();
        self.last_speech_at = now;
        if self.utterance_started_at.is_none() {
            self.utterance_started_at = Some(now);
        }
    }

    pub fn mark_commit(&mut self) {
        self.last_speech_at = Instant::now();
        self.utterance_started_at = None;
    }

    /// Force a clean session.finish() + recycle after 45s of uninterrupted open speech (ported from tinyasr-web live.ts)
    pub fn should_max_utterance_cut(&self, has_open_partial: bool) -> bool {
        has_open_partial
            && self
                .utterance_started_at
                .map(|t| t.elapsed() > Duration::from_secs(45))
                .unwrap_or(false)
    }

    pub fn should_commit_recycle(&self) -> bool {
        self.created_at.elapsed() > Duration::from_secs(90)
    }

    pub fn should_quiet_recycle(&self, has_open_partial: bool) -> bool {
        !has_open_partial
            && self.created_at.elapsed() > Duration::from_secs(75)
            && self.last_speech_at.elapsed() > Duration::from_millis(1800)
    }

    pub fn reset(&mut self) {
        let now = Instant::now();
        self.created_at = now;
        self.last_speech_at = now;
        self.utterance_started_at = None;
    }
}

pub fn extract_text_events(events: &[Event]) -> (Vec<String>, Option<String>) {
    let mut finals = Vec::new();
    let mut partial = None;
    for ev in events {
        match ev {
            Event::Commit(ws) if !ws.is_empty() => {
                let t = join_words(ws);
                if !t.is_empty() {
                    finals.push(t);
                }
            }
            Event::Partial { open, tail } => {
                let a = join_words(open);
                let b = join_words(tail);
                let joined = match (a.is_empty(), b.is_empty()) {
                    (true, true) => String::new(),
                    (false, true) => a,
                    (true, false) => b,
                    (false, false) => format!("{a} {b}"),
                };
                if !joined.is_empty() {
                    partial = Some(joined);
                }
            }
            _ => {}
        }
    }
    (finals, partial)
}


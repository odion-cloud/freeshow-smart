use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedScripture {
    pub reference: String,
    pub book: String,
    pub chapter: u32,
    pub verse: u32,
    pub end_verse: Option<u32>,
    pub kind: String,
    pub confidence: u8,
    pub verse_text: String,
}

#[derive(Debug, Clone)]
pub struct BibleVerseEntry {
    pub book_low: String,
    pub book_disp: String,
    pub chapter: u32,
    pub verse: u32,
    pub text: String,
    pub token_len: u16,
}

#[derive(Debug, Clone)]
pub struct BibleIndex {
    pub name: String,
    /// (canonical_book_lower, chapter) -> verse_count
    pub chapters: HashMap<(String, u32), u32>,
    /// canonical_book_lower -> canonical display name (e.g. "psalm" -> "Psalm")
    pub canonical_names: HashMap<String, String>,
    /// (canonical_book_lower, chapter, verse) -> text
    pub verse_texts: HashMap<(String, u32, u32), String>,
    /// Single-chapter books (e.g. Jude, Philemon, Obadiah, 2 John, 3 John)
    pub single_chapter_books: HashMap<String, String>,
    /// Fast in-memory inverted index for Tier-2 content/quote matching
    pub entries: Vec<BibleVerseEntry>,
    pub inverted: HashMap<String, Vec<u32>>,
    pub avg_len: f32,
}

const AMBIGUOUS_BARE_BOOKS: &[&str] = &["mark", "job", "acts", "numbers", "judges", "ruth"];

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "from", "into", "unto", "upon", "have", "has",
    "had", "are", "was", "were", "will", "shall", "not", "but", "all", "our", "your", "his", "her",
    "him", "she", "they", "them", "their", "you", "who", "whom", "which", "what", "when", "where",
    "how", "why", "also", "then", "than", "there", "here", "one", "out", "can", "may", "did", "does",
    "let", "now", "more", "some", "been", "very", "such", "even", "ever", "just", "over", "said",
    "saying", "say", "god", "jesus", "christ", "yes", "amen", "because", "about", "like", "know",
    "make", "take", "come", "give", "went", "came", "thereof", "therein", "ye", "thee", "thou", "thy",
    "thine", "hath", "doth", "shalt", "wilt", "art",
];

fn normalize_quote_stem(word: &str) -> Option<String> {
    let clean: String = word.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_lowercase();
    if clean.len() < 3 {
        return None;
    }
    // High-signal biblical words kept even if short
    let is_short_keep = matches!(clean.as_str(), "lord" | "soul" | "fear" | "hope" | "help" | "need" | "give" | "love" | "life" | "good" | "word" | "name");
    if !is_short_keep && (clean.len() < 4 || STOPWORDS.contains(&clean.as_str())) {
        return None;
    }
    // Light suffix stemming for accented ASR variants ("blessed"->"bless", "sustainer"->"sustain", "hearts"->"heart", "sanctified"->"sanctif")
    let mut s = clean;
    for suf in ["eth", "est", "ing", "ers", "er", "ed", "es", "s"] {
        if s.len() > suf.len() + 3 && s.ends_with(suf) {
            s.truncate(s.len() - suf.len());
            break;
        }
    }
    Some(s)
}

fn quote_tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .filter_map(normalize_quote_stem)
        .collect()
}

/// Evaluates whether a detected scripture meets the user's Auto-Present Confidence setting.
pub fn should_auto_present(confidence: u8, mode: &str) -> bool {
    match mode {
        "ask" => false,
        "highest" => confidence >= 95,
        "high" => confidence >= 75,
        "medium" => confidence >= 50,
        _ => confidence >= 75,
    }
}

impl BibleIndex {
    fn rebuild_search_index(&mut self) {
        self.entries.clear();
        self.inverted.clear();
        let mut total_len = 0usize;
        for ((book_low, ch, v), txt) in &self.verse_texts {
            let book_disp = self
                .canonical_names
                .get(book_low)
                .cloned()
                .unwrap_or_else(|| book_low.clone());
            let toks = quote_tokens(txt);
            if toks.is_empty() {
                continue;
            }
            let id = self.entries.len() as u32;
            total_len += toks.len();
            let mut seen = std::collections::HashSet::new();
            for t in toks {
                if seen.insert(t.clone()) {
                    self.inverted.entry(t).or_default().push(id);
                }
            }
            self.entries.push(BibleVerseEntry {
                book_low: book_low.clone(),
                book_disp,
                chapter: *ch,
                verse: *v,
                text: txt.clone(),
                token_len: seen.len().min(u16::MAX as usize) as u16,
            });
        }
        self.avg_len = if self.entries.is_empty() {
            10.0
        } else {
            total_len as f32 / self.entries.len() as f32
        };
    }

    /// Fast BM25-inspired content quote matcher for paraphrased or un-cited scripture readings.
    pub fn search_quote(&self, raw_text: &str, active_book: Option<&str>) -> Option<DetectedScripture> {
        if self.entries.is_empty() {
            return None;
        }
        let toks = quote_tokens(raw_text);
        if toks.len() < 3 {
            return None;
        }
        let mut unique_q = Vec::new();
        let mut q_seen = std::collections::HashSet::new();
        for t in &toks {
            if q_seen.insert(t.clone()) {
                unique_q.push(t.clone());
            }
        }
        if unique_q.len() < 3 {
            return None;
        }

        let n_docs = self.entries.len() as f32;
        let mut scores: HashMap<u32, (f32, usize)> = HashMap::new();
        let mut total_idf = 0.0f32;

        for q in &unique_q {
            let Some(postings) = self.inverted.get(q) else {
                continue;
            };
            let df = postings.len() as f32;
            // Skip ultra-common words present in >20% of the Bible
            if df > n_docs * 0.22 && n_docs > 500.0 {
                continue;
            }
            let idf = ((n_docs - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.5);
            total_idf += idf;
            for &doc_id in postings {
                let entry = scores.entry(doc_id).or_insert((0.0, 0));
                entry.0 += idf;
                entry.1 += 1;
            }
        }
        if scores.is_empty() || total_idf < 2.0 {
            return None;
        }

        let q_lower = raw_text.to_lowercase();
        let mut best: Option<(f32, u32, usize)> = None;
        for (doc_id, (raw_score, hit_count)) in scores {
            if hit_count < 3 {
                continue;
            }
            let e = &self.entries[doc_id as usize];
            let norm_denom = 1.0 + 0.45 * ((e.token_len as f32 / self.avg_len.max(1.0)) - 1.0);
            let mut s = raw_score / norm_denom.max(0.75);
            let coverage = hit_count as f32 / (e.token_len.max(3) as f32);
            s *= 0.65 + 0.55 * coverage.min(1.0);
            // Small boost if continuing inside active book
            if active_book.map(|b| b == e.book_low).unwrap_or(false) {
                s *= 1.15;
            }
            // Bigram phrase bonus
            let v_low = e.text.to_lowercase();
            let q_words: Vec<&str> = q_lower.split_whitespace().collect();
            let mut bg_hits = 0usize;
            for w in q_words.windows(2) {
                if w[0].len() >= 3 && w[1].len() >= 3 {
                    let pair = format!("{} {}", w[0], w[1]);
                    if v_low.contains(&pair) {
                        bg_hits += 1;
                    }
                }
            }
            if bg_hits > 0 {
                s *= 1.0 + (bg_hits.min(4) as f32) * 0.14;
            }
            if best.map(|(bs, _, _)| s > bs).unwrap_or(true) {
                best = Some((s, doc_id, hit_count));
            }
        }

        let (best_score, doc_id, hit_count) = best?;
        let e = &self.entries[doc_id as usize];
        let v_coverage = hit_count as f32 / (e.token_len.max(3) as f32);
        let q_coverage = hit_count as f32 / (unique_q.len().max(3) as f32);
        let ratio = (best_score / total_idf.max(1.0)).min(1.4);

        // Require genuinely strong lexical evidence so ordinary preaching never misfires
        if hit_count < 3 || (v_coverage < 0.38 && q_coverage < 0.45 && hit_count < 4) {
            return None;
        }
        let conf_f = 52.0 + ratio * 28.0 + (v_coverage.min(0.8) * 16.0) + ((hit_count.min(6) as f32 - 3.0) * 3.0);
        let confidence = conf_f.round().clamp(55.0, 94.0) as u8;
        if confidence < 68 {
            return None;
        }

        Some(DetectedScripture {
            reference: format!("{} {}:{}", e.book_disp, e.chapter, e.verse),
            book: e.book_disp.clone(),
            chapter: e.chapter,
            verse: e.verse,
            end_verse: None,
            kind: "quote_match".to_string(),
            confidence,
            verse_text: e.text.clone(),
        })
    }
    pub fn list_fsb_files(dir: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("fsb")).unwrap_or(false) {
                    p.file_name().and_then(|s| s.to_str()).map(str::to_string)
                } else {
                    None
                }
            })
            .collect();
        files.sort();
        files
    }

    pub fn load_fsb(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("Failed reading Bible {}: {e}", path.display()))?;
        let json: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid Bible JSON {}: {e}", path.display()))?;

        let bible_obj = if let Some(arr) = json.as_array() {
            arr.get(1).ok_or_else(|| "Unexpected .fsb array structure".to_string())?
        } else {
            &json
        };
        let name = bible_obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Bible")
                    .to_string()
            });

        let books = bible_obj
            .get("books")
            .and_then(Value::as_array)
            .ok_or_else(|| "No 'books' array found in .fsb".to_string())?;

        let mut chapters = HashMap::new();
        let mut canonical_names = HashMap::new();
        let mut verse_texts = HashMap::new();
        let mut chapter_counts: HashMap<String, usize> = HashMap::new();

        for book in books {
            let Some(book_name) = book.get("name").and_then(Value::as_str) else {
                continue;
            };
            let clean_name = book_name.trim().to_string();
            let low = clean_name.to_lowercase();
            canonical_names.insert(low.clone(), clean_name.clone());
            // Map Psalm <-> Psalms transparently
            if low == "psalm" {
                canonical_names.insert("psalms".to_string(), clean_name.clone());
            } else if low == "psalms" {
                canonical_names.insert("psalm".to_string(), clean_name.clone());
            }

            let Some(chs) = book.get("chapters").and_then(Value::as_array) else {
                continue;
            };
            chapter_counts.insert(low.clone(), chs.len());

            for ch in chs {
                let ch_num = ch
                    .get("number")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                    .unwrap_or(0) as u32;
                if ch_num == 0 {
                    continue;
                }
                let Some(verses) = ch.get("verses").and_then(Value::as_array) else {
                    continue;
                };
                let mut max_v = 0u32;
                for v in verses {
                    let v_num = v
                        .get("number")
                        .and_then(|n| n.as_u64().or_else(|| n.as_str().and_then(|s| s.parse().ok())))
                        .unwrap_or(0) as u32;
                    if v_num > max_v {
                        max_v = v_num;
                    }
                    if let Some(txt) = v.get("text").or_else(|| v.get("value")).and_then(Value::as_str) {
                        verse_texts.insert((low.clone(), ch_num, v_num), txt.trim().to_string());
                    }
                }
                if max_v > 0 {
                    chapters.insert((low.clone(), ch_num), max_v);
                }
            }
        }

        let mut single_chapter_books = HashMap::new();
        for (low, cnt) in chapter_counts {
            if cnt == 1 {
                if let Some(disp) = canonical_names.get(&low) {
                    single_chapter_books.insert(low, disp.clone());
                }
            }
        }

        let mut idx = Self {
            name,
            chapters,
            canonical_names,
            verse_texts,
            single_chapter_books,
            entries: Vec::new(),
            inverted: HashMap::new(),
            avg_len: 10.0,
        };
        idx.rebuild_search_index();
        Ok(idx)
    }

    /// Minimal built-in KJV bounds + core quote texts for unit tests / fallback if .fsb is missing.
    pub fn fallback_basic() -> Self {
        let mut idx = Self {
            name: "Built-in Bounds".to_string(),
            chapters: HashMap::new(),
            canonical_names: HashMap::new(),
            verse_texts: HashMap::new(),
            single_chapter_books: HashMap::new(),
            entries: Vec::new(),
            inverted: HashMap::new(),
            avg_len: 10.0,
        };
        let entries: &[(&str, u32, u32)] = &[
            ("Psalm", 103, 22),
            ("Psalm", 119, 176),
            ("Psalm", 121, 8),
            ("Psalm", 139, 24),
            ("Psalm", 68, 35),
            ("Psalm", 55, 22),
            ("Psalm", 46, 11),
            ("Psalm", 23, 6),
            ("Psalm", 92, 15),
            ("1 Peter", 3, 22),
            ("2 Peter", 3, 18),
            ("John", 3, 36),
            ("Romans", 8, 39),
            ("Matthew", 5, 48),
            ("Mark", 2, 28),
            ("Job", 1, 22),
            ("Jude", 1, 25),
            ("Philemon", 1, 25),
            ("Colossians", 1, 29),
            ("Habakkuk", 2, 20),
            ("Deuteronomy", 28, 68),
            ("Proverbs", 4, 27),
            ("Isaiah", 29, 24),
        ];
        for &(book, ch, vc) in entries {
            let low = book.to_lowercase();
            idx.canonical_names.insert(low.clone(), book.to_string());
            if low == "psalm" {
                idx.canonical_names.insert("psalms".to_string(), book.to_string());
            }
            idx.chapters.insert((low.clone(), ch), vc);
            if book == "Jude" || book == "Philemon" {
                idx.single_chapter_books.insert(low, book.to_string());
            }
        }
        let sample_verses: &[(&str, u32, u32, &str)] = &[
            ("psalm", 103, 1, "Bless the LORD, O my soul: and all that is within me, bless his holy name."),
            ("psalm", 46, 1, "God is our refuge and strength, a very present help in trouble."),
            ("psalm", 55, 22, "Cast thy burden upon the LORD, and he shall sustain thee: he shall never suffer the righteous to be moved."),
            ("1 peter", 3, 15, "But sanctify the Lord God in your hearts: and be ready always to give an answer to every man that asketh you a reason of the hope that is in you with meekness and fear."),
            ("psalm", 23, 1, "The LORD is my shepherd; I shall not want."),
            ("john", 3, 16, "For God so loved the world, that he gave his only begotten Son, that whosoever believeth in him should not perish, but have everlasting life."),
        ];
        for &(b, c, v, txt) in sample_verses {
            idx.verse_texts.insert((b.to_string(), c, v), txt.to_string());
        }
        idx.rebuild_search_index();
        idx
    }

    pub fn resolve_book(&self, raw: &str) -> Option<(String, String)> {
        let low = raw.trim().to_lowercase();
        let canonical = self.canonical_names.get(&low)?;
        Some((canonical.to_lowercase(), canonical.clone()))
    }

    pub fn get_verse_count(&self, book_low: &str, ch: u32) -> Option<u32> {
        self.chapters.get(&(book_low.to_string(), ch)).copied()
    }

    pub fn get_verse_text(&self, book_low: &str, ch: u32, v: u32) -> String {
        self.verse_texts
            .get(&(book_low.to_string(), ch, v))
            .cloned()
            .unwrap_or_default()
    }
}

fn word_to_num(word: &str) -> Option<u32> {
    match word {
        "zero" => Some(0),
        "one" | "won" => Some(1),
        "two" | "too" => Some(2),
        "three" => Some(3),
        "four" | "fourth" => Some(4),
        "five" | "fifth" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        "thirteen" => Some(13),
        "fourteen" => Some(14),
        "fifteen" => Some(15),
        "sixteen" => Some(16),
        "seventeen" => Some(17),
        "eighteen" => Some(18),
        "nineteen" => Some(19),
        "twenty" => Some(20),
        "thirty" => Some(30),
        "forty" | "fourty" => Some(40),
        "fifty" => Some(50),
        "sixty" => Some(60),
        "seventy" => Some(70),
        "eighty" => Some(80),
        "ninety" => Some(90),
        _ => None,
    }
}

/// Normalizes accented ASR splits, ordinals, filler "for", and spoken numbers for reference matching.
pub fn normalize_for_scripture(raw: &str) -> String {
    static RE_SPLIT_TEEN: OnceLock<Regex> = OnceLock::new();
    static RE_ORDINALS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    static RE_FILLER_FOR: OnceLock<Regex> = OnceLock::new();
    static RE_CHAP_FOR_VERSE: OnceLock<Regex> = OnceLock::new();
    static RE_VERSE_HOMO: OnceLock<Regex> = OnceLock::new();
    static RE_CHAP_HOMO: OnceLock<Regex> = OnceLock::new();
    static RE_HUNDRED: OnceLock<Regex> = OnceLock::new();
    static RE_DECADE_UNIT: OnceLock<Regex> = OnceLock::new();
    static RE_WORD_NUM: OnceLock<Regex> = OnceLock::new();

    let mut s = raw.replace(['…', '’'], "'").replace("'", "'");
    s = s.replace("…", " ");

    // 1. Join split accented "-teen" words ("fif teen" -> "fifteen")
    let re_teen = RE_SPLIT_TEEN.get_or_init(|| {
        Regex::new(r"(?i)\b(thir|thirt|four|for|fif|fifth|six|seven|eigh|eight|nine)\s*[- ]\s*(?:teen|tin)\b").unwrap()
    });
    s = re_teen
        .replace_all(&s, |caps: &regex::Captures| {
            match caps[1].to_lowercase().as_str() {
                "thir" | "thirt" => "thirteen",
                "four" | "for" => "fourteen",
                "fif" | "fifth" => "fifteen",
                "six" => "sixteen",
                "seven" => "seventeen",
                "eigh" | "eight" => "eighteen",
                "nine" => "nineteen",
                _ => "fifteen",
            }
            .to_string()
        })
        .into_owned();

    // 2. Book ordinal prefixes & phonetic aliases across all 66 books
    let ords = RE_ORDINALS.get_or_init(|| {
        vec![
            (Regex::new(r"(?i)\b(?:first|1st|one)\s+(peter|corinthians|thessalonians|timothy|john|samuel|kings|chronicles)\b").unwrap(), "1 $1"),
            (Regex::new(r"(?i)\b(?:second|2nd|two)\s+(peter|corinthians|thessalonians|timothy|john|samuel|kings|chronicles)\b").unwrap(), "2 $1"),
            (Regex::new(r"(?i)\b(?:third|3rd|three)\s+(john)\b").unwrap(), "3 $1"),
            (Regex::new(r"(?i)\bpsalms\b").unwrap(), "Psalm"),
            (Regex::new(r"(?i)\b(?:sarm|salm|palm|psalm's)\b").unwrap(), "Psalm"),
            (Regex::new(r"(?i)\b(?:have\s+a\s+cu[pk]|ha\s+back\s+up|half\s+a\s+cook|habakuk)\b").unwrap(), "Habakkuk"),
            (Regex::new(r"(?i)\b(?:do\s+the\s+run\s+on\s+me|duty\s+on\s+me|deuteronimy)\b").unwrap(), "Deuteronomy"),
            (Regex::new(r"(?i)\b(?:colosians|colossian|colosian)\b").unwrap(), "Colossians"),
            (Regex::new(r"(?i)\b(?:galatian|galations)\b").unwrap(), "Galatians"),
            (Regex::new(r"(?i)\b(?:ephesian|ephesians)\b").unwrap(), "Ephesians"),
            (Regex::new(r"(?i)\b(?:philipian|phillipians|philipians)\b").unwrap(), "Philippians"),
            (Regex::new(r"(?i)\b(?:thessalonian|tesalonians|thesalonians)\b").unwrap(), "Thessalonians"),
            (Regex::new(r"(?i)\b(?:corinthian|corintians)\b").unwrap(), "Corinthians"),
            (Regex::new(r"(?i)\b(?:ecclesiastis|eclesiastes)\b").unwrap(), "Ecclesiastes"),
            (Regex::new(r"(?i)\b(?:leviticus|leviticos)\b").unwrap(), "Leviticus"),
            (Regex::new(r"(?i)\b(?:filemon|phileman)\b").unwrap(), "Philemon"),
            (Regex::new(r"(?i)\brevelations\b").unwrap(), "Revelation"),
        ]
    });
    for (re, rep) in ords {
        s = re.replace_all(&s, *rep).into_owned();
    }

    // 2b. Spoken & fused "oh"/"o"/"zero" 3-digit hundreds ("1 O 3", "1 o3", "1 03", "1o3", "one oh three" -> "103")
    static RE_OH_HUNDRED_DIGIT: OnceLock<Regex> = OnceLock::new();
    static RE_OH_HUNDRED_WORD: OnceLock<Regex> = OnceLock::new();
    let re_oh_d = RE_OH_HUNDRED_DIGIT.get_or_init(|| {
        Regex::new(r"(?i)\b(one|1)\s*(?:oh|o|zero|0)\s*([1-9])\b").unwrap()
    });
    s = re_oh_d
        .replace_all(&s, |caps: &regex::Captures| {
            let n = caps[2].parse::<u32>().unwrap_or(0);
            format!("{}", 100 + n)
        })
        .into_owned();
    let re_oh_w = RE_OH_HUNDRED_WORD.get_or_init(|| {
        Regex::new(r"(?i)\b(one|1)\s+(?:oh|o|zero|0)\s+(one|two|three|four|five|six|seven|eight|nine)\b").unwrap()
    });
    s = re_oh_w
        .replace_all(&s, |caps: &regex::Captures| {
            let n = word_to_num(&caps[2].to_lowercase()).unwrap_or(0);
            format!("{}", 100 + n)
        })
        .into_owned();

    // 2c. Contextual "some/sam <number> <verse/ver/was/were/v>" -> "Psalm <number> verse"
    static RE_SOME_PSALM: OnceLock<Regex> = OnceLock::new();
    let re_some_ps = RE_SOME_PSALM.get_or_init(|| {
        Regex::new(r"(?i)\b(?:some|sam)\s+(\d{1,3}|one|two|three|four|five|six|seven|eight|nine|ten|twenty|thirty|forty|fifty)([\s,.:]+(?:verse|ver|ves|vs\.?|was|were|v\.?\s|\d))").unwrap()
    });
    s = re_some_ps.replace_all(&s, "Psalm $1$2").into_owned();

    // 2d. Spoken 100-150 without "hundred" after Psalm/chapter ("Psalm one nineteen" -> "Psalm 119", "Psalm one twenty one" -> "Psalm 121")
    static RE_IMPLICIT_HUNDRED: OnceLock<Regex> = OnceLock::new();
    let re_imp_hun = RE_IMPLICIT_HUNDRED.get_or_init(|| {
        Regex::new(r"(?i)\b(psalm|chapter)\s+(one|1)\s+(twenty|thirty|forty|fifty)(?:[-\s]+(one|two|three|four|five|six|seven|eight|nine|[1-9]))?\b").unwrap()
    });
    s = re_imp_hun
        .replace_all(&s, |caps: &regex::Captures| {
            let kw = &caps[1];
            let dec = word_to_num(&caps[3].to_lowercase()).unwrap_or(0);
            let unit = caps.get(4).and_then(|m| m.as_str().parse::<u32>().ok().or_else(|| word_to_num(&m.as_str().to_lowercase()))).unwrap_or(0);
            format!("{kw} {}", 100 + dec + unit)
        })
        .into_owned();

    static RE_IMPLICIT_TEEN_HUNDRED: OnceLock<Regex> = OnceLock::new();
    let re_imp_teen = RE_IMPLICIT_TEEN_HUNDRED.get_or_init(|| {
        Regex::new(r"(?i)\b(psalm|chapter)\s+(one|1)\s+(ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|\d{2})\b").unwrap()
    });
    s = re_imp_teen
        .replace_all(&s, |caps: &regex::Captures| {
            let kw = &caps[1];
            let n = caps[3].parse::<u32>().ok().or_else(|| word_to_num(&caps[3].to_lowercase())).unwrap_or(0);
            format!("{kw} {}", 100 + n)
        })
        .into_owned();

    // 2e. Decade+zero digit speech ("two zero" -> "20", "three zero" -> "30") in scripture context
    static RE_DEC_ZERO: OnceLock<Regex> = OnceLock::new();
    let re_dz = RE_DEC_ZERO.get_or_init(|| {
        Regex::new(r"(?i)\b(chapter|verse|psalm)\s+(one|two|three|four|five|six|seven|eight|nine)\s+(?:zero|oh|o|0)\b").unwrap()
    });
    s = re_dz
        .replace_all(&s, |caps: &regex::Captures| {
            let kw = &caps[1];
            let d = word_to_num(&caps[2].to_lowercase()).unwrap_or(0);
            format!("{kw} {}", d * 10)
        })
        .into_owned();

    // 2f. Phonetic "provides <ch> <v>" -> "Proverbs <ch> <v>"
    static RE_PROVIDES_PROV: OnceLock<Regex> = OnceLock::new();
    let re_prov = RE_PROVIDES_PROV.get_or_init(|| {
        Regex::new(r"(?i)\bprovides(\s+(?:chapter\s+)?\d)").unwrap()
    });
    s = re_prov.replace_all(&s, "Proverbs$1").into_owned();

    // 3. Chapter / verse homophones ("ver 15", "vest 10", "chap 3", "103 was 1")
    let re_ch = RE_CHAP_HOMO.get_or_init(|| {
        Regex::new(r"(?i)\b(?:chap|ch\.?|shapter|shopter|chopter|shouta|shouter)\s+(\d|one|two|three|four|five|six|seven|eight|nine|ten)").unwrap()
    });
    s = re_ch.replace_all(&s, "chapter $1").into_owned();

    let re_vh = RE_VERSE_HOMO.get_or_init(|| {
        Regex::new(r"(?i)\b(?:ver|ves|vs\.?|vest|vast|furs|worse)\s+(\d|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty)").unwrap()
    });
    s = re_vh.replace_all(&s, "verse $1").into_owned();

    // 3b. Recover "was/were/worth/first/for" strictly BETWEEN chapter number and verse number ("Psalm 103 was 1" -> "Psalm 103 verse 1")
    static RE_BETWEEN_NUM_VERSE: OnceLock<Regex> = OnceLock::new();
    let re_bnv = RE_BETWEEN_NUM_VERSE.get_or_init(|| {
        Regex::new(r"(?i)\b([A-Za-z]{3,}\s+\d{1,3})\s+(?:was|were|worth|first|for)\s+(\d{1,3}|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty)\b").unwrap()
    });
    s = re_bnv.replace_all(&s, "$1 verse $2").into_owned();

    // 4. Drop filler "for" before a >=10 number ("verse for fifteen" -> "verse fifteen")
    let re_ff = RE_FILLER_FOR.get_or_init(|| {
        Regex::new(r"(?i)\b(chapter|verse)\s+for\s+(\d{2,3}|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety)\b").unwrap()
    });
    s = re_ff.replace_all(&s, "$1 $2").into_owned();

    // 5. "Peter 3 for 15" -> "Peter 3 verse 15"
    let re_cfv = RE_CHAP_FOR_VERSE.get_or_init(|| {
        Regex::new(r"(?i)\b([A-Za-z]{3,})\s+(\d{1,3})\s+for\s+(\d{2,3}|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty)\b").unwrap()
    });
    s = re_cfv.replace_all(&s, "$1 $2 verse $3").into_owned();

    // 6. Convert "one hundred and three" / "one hundred three" -> "103"
    let re_hun = RE_HUNDRED.get_or_init(|| {
        Regex::new(r"(?i)\b(one|1)\s+hundred(?:\s+and)?\s+(one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|\d{1,2})\b").unwrap()
    });
    s = re_hun
        .replace_all(&s, |caps: &regex::Captures| {
            let n = caps[2].parse::<u32>().ok().or_else(|| word_to_num(&caps[2].to_lowercase())).unwrap_or(0);
            format!("{}", 100 + n)
        })
        .into_owned();

    // 7. Compound decades ("twenty three" -> "23")
    let re_dec = RE_DECADE_UNIT.get_or_init(|| {
        Regex::new(r"(?i)\b(twenty|thirty|forty|fourty|fifty|sixty|seventy|eighty|ninety)[-\s]+(one|two|three|four|five|six|seven|eight|nine)\b").unwrap()
    });
    s = re_dec
        .replace_all(&s, |caps: &regex::Captures| {
            let a = word_to_num(&caps[1].to_lowercase()).unwrap_or(0);
            let b = word_to_num(&caps[2].to_lowercase()).unwrap_or(0);
            format!("{}", a + b)
        })
        .into_owned();

    // 8. Standalone number words in reference context (keep safe: only convert one..ninety when not ambiguous "one" unless near chapter/verse/number)
    let re_wn = RE_WORD_NUM.get_or_init(|| {
        Regex::new(r"(?i)\b(chapter|verse)\s+(one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty|thirty|forty|fourty|fifty|sixty|seventy|eighty|ninety)\b").unwrap()
    });
    s = re_wn
        .replace_all(&s, |caps: &regex::Captures| {
            let kw = &caps[1];
            let n = word_to_num(&caps[2].to_lowercase()).unwrap_or(0);
            format!("{kw} {n}")
        })
        .into_owned();

    // Also bare "<num> <teen>" right after book+chapter (e.g. "1 Peter chapter 3, fifteen")
    let re_bare_word = Regex::new(r"(?i)\b(chapter\s+\d+[,.\s]+)(one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen|twenty)\b").unwrap();
    s = re_bare_word
        .replace_all(&s, |caps: &regex::Captures| {
            let n = word_to_num(&caps[2].to_lowercase()).unwrap_or(0);
            format!("{}{n}", &caps[1])
        })
        .into_owned();

    // 9. Heal ASR slip "1 and 12" -> "11-12" in scripture positions ("Isaiah 29:1 and 12" -> "Isaiah 29:11-12", "verse 1 and 12" -> "verse 11-12")
    static RE_ONE_AND_TWELVE_REF: OnceLock<Regex> = OnceLock::new();
    let re_1_12_ref = RE_ONE_AND_TWELVE_REF.get_or_init(|| {
        Regex::new(r"(?i)\b((?:[1-3]\s+)?[A-Za-z]+(?:\s+chapter)?\s+\d{1,3}(?:\s*[:.,]\s*|\s+(?:verse\s+)?))1\s+and\s+12\b").unwrap()
    });
    s = re_1_12_ref.replace_all(&s, "${1}11-12").into_owned();

    static RE_ONE_AND_TWELVE_VERSE: OnceLock<Regex> = OnceLock::new();
    let re_1_12_v = RE_ONE_AND_TWELVE_VERSE.get_or_init(|| {
        Regex::new(r"(?i)\b(verse)\s+1\s+and\s+12\b").unwrap()
    });
    s = re_1_12_v.replace_all(&s, "$1 11-12").into_owned();

    s
}

pub enum ScriptureAction {
    Present(DetectedScripture),
    ClearSlide,
}

pub struct ScriptureEngine {
    pub active_book: Option<(String, String)>,
    pub active_chapter: Option<u32>,
    pub active_verse: Option<u32>,
    cooldowns: HashMap<String, Instant>,
    recent_tail: String,
    recent_tail_at: Option<Instant>,
    pub cooldown_sec: u64,
}

impl ScriptureEngine {
    pub fn new(cooldown_sec: u64) -> Self {
        Self {
            active_book: None,
            active_chapter: None,
            active_verse: None,
            cooldowns: HashMap::new(),
            recent_tail: String::new(),
            recent_tail_at: None,
            cooldown_sec,
        }
    }

    pub fn reset(&mut self) {
        self.active_book = None;
        self.active_chapter = None;
        self.active_verse = None;
        self.cooldowns.clear();
        self.recent_tail.clear();
        self.recent_tail_at = None;
    }

    fn is_cooling_down(&mut self, ref_str: &str) -> bool {
        let now = Instant::now();
        let dur = Duration::from_secs(self.cooldown_sec);
        if self.cooldowns.len() > 60 {
            self.cooldowns.retain(|_, ts| now.duration_since(*ts) < Duration::from_secs(120));
        }
        if let Some(last) = self.cooldowns.get(ref_str) {
            if now.duration_since(*last) < dur {
                return true;
            }
        }
        self.cooldowns.insert(ref_str.to_string(), now);
        false
    }

    pub fn process_text(&mut self, raw_text: &str, is_final: bool, bible: &BibleIndex) -> Option<ScriptureAction> {
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return None;
        }

        // Cross-utterance stitch for pause-split references ("1 Peter chapter 3." | "15. But sanctify...")
        let combined = if let Some(ts) = self.recent_tail_at {
            if ts.elapsed() < Duration::from_secs(6)
                && !self.recent_tail.contains(':')
                && Regex::new(r"(?i)^\s*(?:chapter|verse|ver|\d+|fifteen|fourteen|thirteen|sixteen|seventeen|eighteen|nineteen)\b")
                    .unwrap()
                    .is_match(trimmed)
            {
                format!("{} {}", self.recent_tail, trimmed)
            } else {
                trimmed.to_string()
            }
        } else {
            trimmed.to_string()
        };

        if is_final {
            let words: Vec<&str> = trimmed.split_whitespace().collect();
            let tail_start = words.len().saturating_sub(10);
            self.recent_tail = words[tail_start..].join(" ");
            self.recent_tail_at = Some(Instant::now());
        }

        let norm = normalize_for_scripture(&combined);

        static RE_CLEAR: OnceLock<Regex> = OnceLock::new();
        static RE_EXPLICIT: OnceLock<Regex> = OnceLock::new();
        static RE_SINGLE_CH: OnceLock<Regex> = OnceLock::new();
        static RE_CHAPTER_ONLY: OnceLock<Regex> = OnceLock::new();
        static RE_NEXT_VERSE: OnceLock<Regex> = OnceLock::new();
        static RE_PREV_VERSE: OnceLock<Regex> = OnceLock::new();
        static RE_REL_VERSE: OnceLock<Regex> = OnceLock::new();
        static RE_CUE: OnceLock<Regex> = OnceLock::new();

        if RE_CLEAR
            .get_or_init(|| Regex::new(r"(?i)\b(?:clear|hide|remove)\s+(?:the\s+)?(?:slide|scripture|screen)\b").unwrap())
            .is_match(&norm)
        {
            return Some(ScriptureAction::ClearSlide);
        }

        let re_cue = RE_CUE.get_or_init(|| {
            Regex::new(r"(?i)\b(?:turn|open|read|reading|look|scripture|bible|chapter|verse|psalm|give\s+me|show\s+me|go\s+to)\b").unwrap()
        });
        static RE_RESET_V1_CUE: OnceLock<Regex> = OnceLock::new();
        let has_reset_to_v1_cue = RE_RESET_V1_CUE
            .get_or_init(|| {
                Regex::new(r"(?i)\b(?:back\s+to|go\s+back|from\s+(?:the\s+)?(?:beginning|top|start|verse\s+1)|start(?:ing)?\s+(?:at|from)\s+(?:verse\s+1|the\s+beginning)|first\s+verse|top\s+of\s+(?:the\s+)?chapter|beginning\s+of\s+(?:the\s+)?chapter|read\s+from\s+(?:verse\s+)?1)\b").unwrap()
            })
            .is_match(&norm);

        // 1. Explicit <Book> [chapter] <Ch> ( : | , | verse | space ) <V> [ - | to | through | and <EndV> ]
        let re_exp = RE_EXPLICIT.get_or_init(|| {
            Regex::new(r"(?i)\b((?:[1-3]\s+)?[A-Za-z]+)(?:\s+(chapter))?\s+(\d{1,3})(?:\s*[:.]\s*|\s*[,;\s]\s*(?:verse\s+)?|\s+verse\s+)(\d{1,3})(?:\s*([-–—]|to|through|and)\s*(\d{1,3}))?\b").unwrap()
        });

        let mut best_match: Option<DetectedScripture> = None;
        for caps in re_exp.captures_iter(&norm) {
            let full_m = caps.get(0).unwrap();
            let raw_book = caps[1].trim();
            let has_chap_word = caps.get(2).is_some();
            let ch: u32 = caps[3].parse().unwrap_or(0);
            let v: u32 = caps[4].parse().unwrap_or(0);
            let range_sep = caps.get(5).map(|m| m.as_str().to_lowercase());
            let end_v: Option<u32> = caps.get(6).and_then(|m| m.as_str().parse().ok());
            if ch == 0 || v == 0 {
                continue;
            }
            let Some((book_low, book_disp)) = bible.resolve_book(raw_book) else {
                continue;
            };
            // Guard ambiguous bare books ("the play has acts 3 and 4", "give me a mark 2 5")
            let raw_str = full_m.as_str();
            let has_colon_or_verse = raw_str.contains(':') || raw_str.to_lowercase().contains("verse");
            if AMBIGUOUS_BARE_BOOKS.contains(&book_low.as_str()) && !has_chap_word && !has_colon_or_verse {
                let ctx_start = full_m.start().saturating_sub(45);
                if !re_cue.is_match(&norm[ctx_start..full_m.end()]) {
                    continue;
                }
            }
            let Some(vc) = bible.get_verse_count(&book_low, ch) else {
                continue;
            };
            if v > vc {
                continue;
            }
            // "and" conjunction only spans nearby verses (<=3); "to"/"through"/"-" spans up to +15
            let max_span = if range_sep.as_deref() == Some("and") { 3 } else { 15 };
            let valid_end = end_v.filter(|&e| e > v && e <= vc && e <= v + max_span);
            let ref_str = if let Some(ev) = valid_end {
                format!("{book_disp} {ch}:{v}-{ev}")
            } else {
                format!("{book_disp} {ch}:{v}")
            };
            best_match = Some(DetectedScripture {
                reference: ref_str,
                book: book_disp,
                chapter: ch,
                verse: v,
                end_verse: valid_end,
                kind: "explicit_ref".to_string(),
                confidence: 98,
                verse_text: bible.get_verse_text(&book_low, ch, v),
            });
        }

        if let Some(m) = best_match {
            let book_low = m.book.to_lowercase();
            // Same-chapter backward-to-:1 anti-regression guard:
            // When already on Book C:10..19 (e.g. Isaiah 29:11), never regress to Book C:1 on a truncated/misheard ":1"
            // unless the speaker explicitly cues a reset ("go back to", "from verse 1", "beginning of chapter").
            let same_chapter_teen_to_one = self
                .active_book
                .as_ref()
                .map(|(ab, _)| ab == &book_low)
                .unwrap_or(false)
                && self.active_chapter == Some(m.chapter)
                && matches!(self.active_verse, Some(av) if (10..=19).contains(&av))
                && m.verse == 1
                && !has_reset_to_v1_cue;
            if same_chapter_teen_to_one {
                return None;
            }
            self.active_book = Some((book_low, m.book.clone()));
            self.active_chapter = Some(m.chapter);
            self.active_verse = Some(m.verse);
            if !self.is_cooling_down(&m.reference) {
                return Some(ScriptureAction::Present(m));
            }
            return None;
        }

        // 2. Single-chapter books ("Jude 24", "Philemon 6")
        let re_sc = RE_SINGLE_CH.get_or_init(|| Regex::new(r"(?i)\b([A-Za-z]+)(?:\s+verse)?\s+(\d{1,3})\b").unwrap());
        for caps in re_sc.captures_iter(&norm) {
            let raw_book = caps[1].trim().to_lowercase();
            if let Some(book_disp) = bible.single_chapter_books.get(&raw_book) {
                let v: u32 = caps[2].parse().unwrap_or(0);
                let book_low = book_disp.to_lowercase();
                if let Some(vc) = bible.get_verse_count(&book_low, 1) {
                    if v >= 1 && v <= vc {
                        let ref_str = format!("{book_disp} 1:{v}");
                        self.active_book = Some((book_low.clone(), book_disp.clone()));
                        self.active_chapter = Some(1);
                        self.active_verse = Some(v);
                        if !self.is_cooling_down(&ref_str) {
                            return Some(ScriptureAction::Present(DetectedScripture {
                                reference: ref_str,
                                book: book_disp.clone(),
                                chapter: 1,
                                verse: v,
                                end_verse: None,
                                kind: "single_chapter_ref".to_string(),
                                confidence: 96,
                                verse_text: bible.get_verse_text(&book_low, 1, v),
                            }));
                        }
                        return None;
                    }
                }
            }
        }

        // 3. Relative navigation ("next verse", "previous verse", "verse 19")
        // Veto relative drift onto the OLD active book whenever ANY other book is mentioned in the utterance!
        let mentions_other_book = self.active_book.as_ref().map(|(active_low, _)| {
            let re_any_book = Regex::new(r"(?i)\b(?:[1-3]\s+)?([A-Za-z]+)(?:\s+(?:chapter|\d{1,3}))?\b").unwrap();
            for caps in re_any_book.captures_iter(&norm) {
                let tok = caps[0].trim();
                let word = caps[1].trim().to_lowercase();
                if AMBIGUOUS_BARE_BOOKS.contains(&word.as_str()) {
                    // Only treat ambiguous nouns as books if followed by chapter or digits
                    if !tok.contains(' ') {
                        continue;
                    }
                }
                if let Some((bl, _)) = bible.resolve_book(tok).or_else(|| bible.resolve_book(&word)) {
                    if &bl != active_low {
                        return true;
                    }
                }
            }
            false
        }).unwrap_or(false);

        if !mentions_other_book {
            if let (Some((book_low, book_disp)), Some(ch), Some(cur_v)) = (self.active_book.clone(), self.active_chapter, self.active_verse) {
                let vc = bible.get_verse_count(&book_low, ch).unwrap_or(0);
                if RE_NEXT_VERSE
                    .get_or_init(|| Regex::new(r"(?i)\b(?:next\s+verse|keep\s+reading|read\s+on|continue\s+reading)\b").unwrap())
                    .is_match(&norm)
                    && cur_v < vc
                {
                    let nv = cur_v + 1;
                    let ref_str = format!("{book_disp} {ch}:{nv}");
                    self.active_verse = Some(nv);
                    self.cooldowns.insert(ref_str.clone(), Instant::now());
                    return Some(ScriptureAction::Present(DetectedScripture {
                        reference: ref_str,
                        book: book_disp,
                        chapter: ch,
                        verse: nv,
                        end_verse: None,
                        kind: "next_verse".to_string(),
                        confidence: 95,
                        verse_text: bible.get_verse_text(&book_low, ch, nv),
                    }));
                }
                if RE_PREV_VERSE
                    .get_or_init(|| Regex::new(r"(?i)\b(?:previous\s+verse|go\s+back|back\s+up)\b").unwrap())
                    .is_match(&norm)
                    && cur_v > 1
                {
                    let pv = cur_v - 1;
                    let ref_str = format!("{book_disp} {ch}:{pv}");
                    self.active_verse = Some(pv);
                    self.cooldowns.insert(ref_str.clone(), Instant::now());
                    return Some(ScriptureAction::Present(DetectedScripture {
                        reference: ref_str,
                        book: book_disp,
                        chapter: ch,
                        verse: pv,
                        end_verse: None,
                        kind: "prev_verse".to_string(),
                        confidence: 95,
                        verse_text: bible.get_verse_text(&book_low, ch, pv),
                    }));
                }
                let re_rv = RE_REL_VERSE.get_or_init(|| Regex::new(r"(?i)\bverse\s+(\d{1,3})\b").unwrap());
                if let Some(caps) = re_rv.captures_iter(&norm).last() {
                    let tv: u32 = caps[1].parse().unwrap_or(0);
                    let blocked_teen_to_one = (10..=19).contains(&cur_v) && tv == 1 && !has_reset_to_v1_cue;
                    if !blocked_teen_to_one && tv >= 1 && tv <= vc && tv != cur_v {
                        let ref_str = format!("{book_disp} {ch}:{tv}");
                        self.active_verse = Some(tv);
                        if !self.is_cooling_down(&ref_str) {
                            return Some(ScriptureAction::Present(DetectedScripture {
                                reference: ref_str,
                                book: book_disp,
                                chapter: ch,
                                verse: tv,
                                end_verse: None,
                                kind: "goto_verse".to_string(),
                                confidence: 94,
                                verse_text: bible.get_verse_text(&book_low, ch, tv),
                            }));
                        }
                        return None;
                    }
                }
            }
        }

        // 4. Chapter-only reference ONLY on final utterances (never slam :1 on an interim pause like "1 Peter chapter 3...")
        if is_final {
            let re_co = RE_CHAPTER_ONLY.get_or_init(|| {
                Regex::new(r"(?i)\b((?:[1-3]\s+)?[A-Za-z]+)\s+chapter\s+(\d{1,3})\b").unwrap()
            });
            if let Some(caps) = re_co.captures_iter(&norm).last() {
                if let Some((book_low, book_disp)) = bible.resolve_book(&caps[1]) {
                    let ch: u32 = caps[2].parse().unwrap_or(0);
                    // Never regress same-chapter active verse >= 2 back to :1 on a chapter-only mention ("Isaiah chapter 29")
                    let already_in_same_chapter = self
                        .active_book
                        .as_ref()
                        .map(|(ab, _)| ab == &book_low)
                        .unwrap_or(false)
                        && self.active_chapter == Some(ch)
                        && self.active_verse.unwrap_or(0) >= 2;
                    if already_in_same_chapter && !has_reset_to_v1_cue {
                        return None;
                    }
                    if bible.get_verse_count(&book_low, ch).is_some() {
                        let ref_str = format!("{book_disp} {ch}:1");
                        self.active_book = Some((book_low.clone(), book_disp.clone()));
                        self.active_chapter = Some(ch);
                        self.active_verse = Some(1);
                        if !self.is_cooling_down(&ref_str) {
                            return Some(ScriptureAction::Present(DetectedScripture {
                                reference: ref_str,
                                book: book_disp,
                                chapter: ch,
                                verse: 1,
                                end_verse: None,
                                kind: "goto_chapter".to_string(),
                                confidence: 88,
                                verse_text: bible.get_verse_text(&book_low, ch, 1),
                            }));
                        }
                    }
                }
            }
        }

        // 5. Tier-2 BM25 content quote matcher (only on final utterances when explicit/relative rules found nothing)
        if is_final {
            let active_low = self.active_book.as_ref().map(|(b, _)| b.as_str());
            if let Some(q_match) = bible.search_quote(trimmed, active_low) {
                let book_low = q_match.book.to_lowercase();
                self.active_book = Some((book_low, q_match.book.clone()));
                self.active_chapter = Some(q_match.chapter);
                self.active_verse = Some(q_match.verse);
                if !self.is_cooling_down(&q_match.reference) {
                    return Some(ScriptureAction::Present(q_match));
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_1_peter_3_15_variants() {
        let bible = BibleIndex::fallback_basic();
        for sample in [
            "1 Peter chapter 3, 15. But sanctify the Lord God in your hearts",
            "First Peter chapter three, verse for fifteen.",
            "1 Peter 3 for 15",
            "1 Peter chapter three verse fif teen",
        ] {
            let mut eng = ScriptureEngine::new(1);
            let res = eng.process_text(sample, true, &bible);
            match res {
                Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "1 Peter 3:15", "sample={sample}"),
                _ => panic!("expected 1 Peter 3:15 for {sample}"),
            }
        }
    }

    #[test]
    fn detects_psalm_103_1_and_navigation() {
        let bible = BibleIndex::fallback_basic();
        let mut eng = ScriptureEngine::new(1);
        let first = eng.process_text("Why are we giving thanks to God as a church? Psalm 103, verse 1.", true, &bible);
        match first {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:1"),
            _ => panic!("expected Psalm 103:1"),
        }
        let next = eng.process_text("next verse", true, &bible);
        match next {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:2"),
            _ => panic!("expected Psalm 103:2"),
        }
        let prev = eng.process_text("previous verse", true, &bible);
        match prev {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:1"),
            _ => panic!("expected Psalm 103:1"),
        }
    }

    #[test]
    fn detects_single_chapter_and_guards_everyday_nouns() {
        let bible = BibleIndex::fallback_basic();
        let mut eng = ScriptureEngine::new(1);
        assert!(eng.process_text("give me a mark 2 please", true, &bible).is_none());
        assert!(eng.process_text("starting my job 1 tomorrow", true, &bible).is_none());
        match eng.process_text("open Jude 24 together", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Jude 1:24"),
            _ => panic!("expected Jude 1:24"),
        }
    }

    #[test]
    fn stitches_cross_utterance_split() {
        let bible = BibleIndex::fallback_basic();
        let mut eng = ScriptureEngine::new(1);
        let _ = eng.process_text("1 Peter chapter 3.", true, &bible);
        match eng.process_text("fifteen. But sanctify the Lord God", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "1 Peter 3:15"),
            _ => panic!("expected stitched 1 Peter 3:15"),
        }
    }

    #[test]
    fn handles_real_user_transcripts_across_tinyasr_peel_and_kirinki() {
        let bible = BibleIndex::fallback_basic();

        // TinyASR: "Psalm 1 O 3 ver 1"
        let mut e1 = ScriptureEngine::new(1);
        match e1.process_text("Why are we giving thanks to God as a church? Psalm 1 O 3 ver 1.", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:1"),
            _ => panic!("TinyASR Psalm 1 O 3 ver 1 failed"),
        }

        // Peel after 1 Peter 3:15 — must NOT drift to 1 Peter 3:16 or 1 Peter 3:1
        let mut e2 = ScriptureEngine::new(1);
        let _ = e2.process_text("1 Peter 3:15. But sanctify the Lord God in your heart", true, &bible);
        match e2.process_text("Giving thanks to God as a church. Psalm one oh three, verse one. Bless the Lord who my soul.", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:1"),
            _ => panic!("Peel Psalm one oh three, verse one failed"),
        }

        // Kirinki: "Some one oh three was one. Blessed and Lord who my soul"
        let mut e3 = ScriptureEngine::new(1);
        let _ = e3.process_text("1 Peter 3:15.", true, &bible);
        match e3.process_text("Why are we giving thanks to God as a church, Some one oh three was one. Blessed and Lord who my soul", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:1"),
            _ => panic!("Kirinki Some one oh three was one failed"),
        }

        // General 100+ chapter without "hundred"
        let mut e4 = ScriptureEngine::new(1);
        match e4.process_text("Turn to Psalm one nineteen verse 11", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 119:11"),
            _ => panic!("Psalm 119:11 failed"),
        }

        // BM25 quote matching without explicit reference
        let mut e5 = ScriptureEngine::new(1);
        match e5.process_text("Thank you for being our present help in trouble", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 46:1"),
            _ => panic!("BM25 quote match Psalm 46:1 failed"),
        }

        // Fused TinyASR / accented variants: "psalm 1 o3 verse 1", "psalm 1 03 verse 3", "1o3"
        let mut e6 = ScriptureEngine::new(1);
        match e6.process_text("psalm 1 o3 verse 1", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:1"),
            _ => panic!("fused psalm 1 o3 verse 1 failed"),
        }
        let mut e7 = ScriptureEngine::new(1);
        match e7.process_text("psalm 1 03 verse 3", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Psalm 103:3"),
            _ => panic!("fused psalm 1 03 verse 3 failed"),
        }

        assert!(should_auto_present(98, "highest"));
        assert!(should_auto_present(95, "highest"));
        assert!(!should_auto_present(85, "highest"));
        assert!(should_auto_present(85, "high"));
        assert!(!should_auto_present(85, "ask"));
        assert!(should_auto_present(65, "medium"));
    }

    #[test]
    fn heals_isaiah_29_1_and_12_and_blocks_uncued_regression_to_v1() {
        let bible = BibleIndex::fallback_basic();

        // 1. Direct ASR slip "Isaiah 29:1 and 12" -> heals to Isaiah 29:11-12 (never 29:1!)
        let mut e1 = ScriptureEngine::new(1);
        match e1.process_text("In Isaiah 29:1 and 12 the vision of all is become unto you as the words of a book that is sealed", true, &bible) {
            Some(ScriptureAction::Present(d)) => {
                assert_eq!(d.reference, "Isaiah 29:11-12");
                assert_eq!(d.verse, 11);
                assert_eq!(d.end_verse, Some(12));
            }
            _ => panic!("expected Isaiah 29:11-12 for 'Isaiah 29:1 and 12'"),
        }

        // 2. While on Isaiah 29:11, uncued "Isaiah 29:1" or "Isaiah chapter 29" must NOT regress to 29:1
        assert!(e1.process_text("Isaiah 29:1", true, &bible).is_none());
        assert!(e1.process_text("as we read in Isaiah chapter 29 about the sealed book", true, &bible).is_none());
        assert_eq!(e1.active_verse, Some(11));

        // 3. Explicit backward/reset cue ("go back to Isaiah 29:1") MUST still work
        match e1.process_text("Now let's go back to Isaiah 29:1", true, &bible) {
            Some(ScriptureAction::Present(d)) => assert_eq!(d.reference, "Isaiah 29:1"),
            _ => panic!("expected explicit 'go back to Isaiah 29:1' to succeed"),
        }
    }
}

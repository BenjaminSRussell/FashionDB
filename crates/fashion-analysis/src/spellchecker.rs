//! Faithful port of `pyspellchecker` 0.9.1 (`SpellChecker(language="en")`).
//!
//! The English word-frequency list is the one shipped by the Python package
//! (`resources/en.json.gz`, MIT licensed, see resources/README).
//! Known deviation: where several candidates tie on frequency Python picks
//! by set-iteration (hash-seed dependent) order; we pick the lexicographically
//! smallest. [`SpellChecker::correction_ties`] exposes the tied set.

use crate::pyutil::{is_py_space, py_strip};
use flate2::read::GzDecoder;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::sync::OnceLock;
use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

static EN_GZ: &[u8] = include_bytes!("../resources/en.json.gz");

pub struct SpellChecker {
    dict: HashMap<String, u64>,
    letters: BTreeSet<char>,
    total: u64,
    longest: usize,
    distance: u8,
}

fn float_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"^[+-]?(?:\d+(?:_\d+)*(?:\.(?:\d+(?:_\d+)*)?)?|\.\d+(?:_\d+)*)(?:[eE][+-]?\d+(?:_\d+)*)?$",
        )
        .unwrap()
    })
}

/// Would Python's `float(s)` succeed?
pub fn py_float_parses(s: &str) -> bool {
    let t = py_strip(s);
    let body = t.strip_prefix(['+', '-']).unwrap_or(t).to_lowercase();
    if matches!(body.as_str(), "inf" | "infinity" | "nan") {
        return true;
    }
    float_re().is_match(t) && !t.chars().any(is_py_space)
}

impl SpellChecker {
    /// `SpellChecker(language="en")`.
    pub fn english() -> Self {
        let mut raw = String::new();
        GzDecoder::new(EN_GZ)
            .read_to_string(&mut raw)
            .expect("embedded en.json.gz is valid gzip");
        let parsed: HashMap<String, u64> =
            serde_json::from_str(&raw).expect("embedded en.json.gz is valid JSON");
        let mut s = SpellChecker {
            dict: HashMap::with_capacity(parsed.len()),
            letters: BTreeSet::new(),
            total: 0,
            longest: 0,
            distance: 2,
        };
        for (k, v) in parsed {
            *s.dict.entry(k.to_lowercase()).or_insert(0) += v;
        }
        s.recompute();
        s
    }

    fn recompute(&mut self) {
        self.total = self.dict.values().sum();
        self.longest = self
            .dict
            .keys()
            .map(|k| k.chars().count())
            .max()
            .unwrap_or(0);
        self.letters = self.dict.keys().flat_map(|k| k.chars()).collect();
    }

    /// `distance` setter semantics: only 1 or 2 are accepted.
    pub fn set_distance(&mut self, d: i64) {
        if (1..=2).contains(&d) {
            self.distance = d as u8;
        }
    }

    /// `word_frequency.load_words(words)` (each occurrence adds 1, lower-cased).
    pub fn load_words<I, S>(&mut self, words: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for w in words {
            let w = w.as_ref().to_lowercase();
            self.longest = self.longest.max(w.chars().count());
            self.letters.extend(w.chars());
            self.total += 1;
            *self.dict.entry(w).or_insert(0) += 1;
        }
    }

    pub fn frequency(&self, word: &str) -> u64 {
        self.dict.get(&word.to_lowercase()).copied().unwrap_or(0)
    }
    pub fn contains(&self, word: &str) -> bool {
        self.dict.contains_key(&word.to_lowercase())
    }
    pub fn total_words(&self) -> u64 {
        self.total
    }
    pub fn unique_words(&self) -> usize {
        self.dict.len()
    }
    pub fn longest_word_length(&self) -> usize {
        self.longest
    }
    pub fn letters(&self) -> String {
        self.letters.iter().collect()
    }

    fn should_check(&self, word: &str) -> bool {
        let n = word.chars().count();
        if n == 1
            && word
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_punctuation())
        {
            return false;
        }
        if n > self.longest + 3 {
            return false;
        }
        let lower = word.to_lowercase();
        if matches!(lower.as_str(), "nan" | "inf" | "infinity") {
            return true;
        }
        !py_float_parses(word)
    }

    /// `known(words)`
    pub fn known<I, S>(&self, words: I) -> BTreeSet<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        words
            .into_iter()
            .map(|w| w.as_ref().to_lowercase())
            .filter(|w| self.dict.contains_key(w) && self.should_check(w))
            .collect()
    }

    /// `unknown(words)`
    pub fn unknown<I, S>(&self, words: I) -> BTreeSet<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        words
            .into_iter()
            .filter(|w| self.should_check(w.as_ref()))
            .map(|w| w.as_ref().to_lowercase())
            .filter(|w| !self.dict.contains_key(w))
            .collect()
    }

    /// `edit_distance_1(word)`
    pub fn edit_distance_1(&self, word: &str) -> BTreeSet<String> {
        let w = word.to_lowercase();
        let mut out = BTreeSet::new();
        if !self.should_check(&w) {
            out.insert(w);
            return out;
        }
        let ch: Vec<char> = w.chars().collect();
        for i in 0..=ch.len() {
            let (l, r) = ch.split_at(i);
            let ls: String = l.iter().collect();
            if !r.is_empty() {
                out.insert(format!("{}{}", ls, r[1..].iter().collect::<String>()));
            }
            if r.len() > 1 {
                out.insert(format!(
                    "{}{}{}{}",
                    ls,
                    r[1],
                    r[0],
                    r[2..].iter().collect::<String>()
                ));
            }
            for c in &self.letters {
                if !r.is_empty() {
                    out.insert(format!("{}{}{}", ls, c, r[1..].iter().collect::<String>()));
                }
                out.insert(format!("{}{}{}", ls, c, r.iter().collect::<String>()));
            }
        }
        out
    }

    /// `known(edit_distance_1(word))` without materialising the edit set.
    fn known_ed1(&self, word: &str, out: &mut BTreeSet<String>) {
        let w = word.to_lowercase();
        if !self.should_check(&w) {
            return; // edit_distance_1 would return {w}, and known() drops it again
        }
        let ch: Vec<char> = w.chars().collect();
        let mut buf = String::with_capacity(w.len() + 4);
        let mut probe = |buf: &str| {
            if self.dict.contains_key(buf) && self.should_check(buf) {
                out.insert(buf.to_string());
            }
        };
        for i in 0..=ch.len() {
            if i < ch.len() {
                buf.clear();
                buf.extend(&ch[..i]);
                buf.extend(&ch[i + 1..]);
                probe(&buf);
            }
            if i + 1 < ch.len() {
                buf.clear();
                buf.extend(&ch[..i]);
                buf.push(ch[i + 1]);
                buf.push(ch[i]);
                buf.extend(&ch[i + 2..]);
                probe(&buf);
            }
            for c in &self.letters {
                if i < ch.len() {
                    buf.clear();
                    buf.extend(&ch[..i]);
                    buf.push(*c);
                    buf.extend(&ch[i + 1..]);
                    probe(&buf);
                }
                buf.clear();
                buf.extend(&ch[..i]);
                buf.push(*c);
                buf.extend(&ch[i..]);
                probe(&buf);
            }
        }
    }

    /// `candidates(word)`
    pub fn candidates(&self, word: &str) -> Option<BTreeSet<String>> {
        if !self.known([word]).is_empty() {
            return Some(BTreeSet::from([word.to_string()]));
        }
        if !self.should_check(word) {
            return Some(BTreeSet::from([word.to_string()]));
        }
        let res = self.edit_distance_1(word);
        let tmp = self.known(res.iter());
        if !tmp.is_empty() {
            return Some(tmp);
        }
        if self.distance == 2 {
            let mut alt: BTreeSet<String> = BTreeSet::new();
            for e1 in res.iter().filter(|w| self.should_check(w)) {
                self.known_ed1(&e1.to_lowercase(), &mut alt);
            }
            if !alt.is_empty() {
                return Some(alt);
            }
        }
        None
    }

    fn remove_diacritics(s: &str) -> String {
        s.nfkd()
            .filter(|c| canonical_combining_class(*c) == 0)
            .collect()
    }

    /// `correction(word)` plus the set of candidates tied for the maximum frequency.
    pub fn correction_ties(&self, word: &str) -> (Option<String>, Vec<String>) {
        let Some(cands) = self.candidates(word) else {
            return (None, vec![]);
        };
        let plain = Self::remove_diacritics(word);
        let dia: Vec<&String> = cands
            .iter()
            .filter(|c| Self::remove_diacritics(c) == plain)
            .collect();
        let pool: Vec<&String> = if dia.is_empty() {
            cands.iter().collect()
        } else {
            dia
        };
        let max = pool.iter().map(|c| self.frequency(c)).max().unwrap_or(0);
        let tied: Vec<String> = pool
            .iter()
            .filter(|c| self.frequency(c) == max)
            .map(|c| (*c).clone())
            .collect();
        (tied.first().cloned(), tied)
    }

    /// `correction(word)`
    pub fn correction(&self, word: &str) -> Option<String> {
        self.correction_ties(word).0
    }
}

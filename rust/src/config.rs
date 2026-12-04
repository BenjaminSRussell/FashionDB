//! Validation thresholds and phrase lists, mirroring `RuleValidationConfig`
//! in `beans/clean.py`.

/// Configuration for rule validation. The three numeric thresholds are the
/// tunables exposed on the CLI; the phrase lists match the Python defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleValidationConfig {
    pub min_word_count: usize,
    pub max_word_count: usize,
    pub min_quality_score: i64,
    /// Regular expressions (case-insensitive) that mark promotional copy.
    pub promotional_phrases: Vec<String>,
    /// Regular expressions (case-insensitive) that mark navigation chrome.
    pub navigational_phrases: Vec<String>,
    /// Plain substrings; at least one must appear in the lowercased rule text.
    pub required_keywords: Vec<String>,
    /// Plain substrings; at least one must appear for the rule to read as advice.
    pub advice_indicators: Vec<String>,
}

impl Default for RuleValidationConfig {
    fn default() -> Self {
        Self {
            min_word_count: 5,
            max_word_count: 50,
            min_quality_score: 7,
            promotional_phrases: to_strings(&[
                "check out",
                "discover",
                "learn more",
                "sign up",
                "subscribe",
                "podcast",
                "newsletter",
                "article",
                "click here",
                "visit",
                "website",
                "blog",
                "download",
                "free",
                "trial",
                "today",
                "shop now",
                "buy",
                "purchase",
                // Python used the escaped form `\™` / `\®`; these are literal
                // characters, so they are spelled out here.
                "™",
                "®",
            ]),
            navigational_phrases: to_strings(&[
                "menu",
                "navigation",
                "search",
                "home",
                "about",
                "contact",
                "page",
                "section",
            ]),
            required_keywords: to_strings(&[
                "wear",
                "dress",
                "match",
                "pair",
                "combine",
                "avoid",
                "choose",
                "fit",
                "style",
                "coordinate",
                "color",
                "pattern",
                "fabric",
                "material",
                "accessory",
                "accessories",
                "suit",
                "shirt",
                "pants",
                "shoes",
                "outfit",
                "formal",
                "casual",
                "business",
                "occasion",
            ]),
            advice_indicators: to_strings(&[
                "should",
                "must",
                "avoid",
                "always",
                "never",
                "try",
                "consider",
                "recommended",
            ]),
        }
    }
}

fn to_strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

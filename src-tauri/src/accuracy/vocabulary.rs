//! What custom-word correction may touch.

use std::collections::HashSet;

use once_cell::sync::Lazy;

static COMMON_WORDS: Lazy<HashSet<&'static str>> = Lazy::new(|| {
    include_str!("common_words.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .flat_map(str::split_whitespace)
        .collect()
});

/// Whether `key` (lowercase, alphanumeric) is a frequent English word. Fuzzy
/// correction leaves these alone unless they spell the custom word exactly:
/// a model that wrote "head" almost always heard "head", not "Heed".
pub fn is_common_word(key: &str) -> bool {
    COMMON_WORDS.contains(key)
}

#[cfg(test)]
mod tests {
    use super::is_common_word;

    #[test]
    fn list_has_frequent_words_but_not_names() {
        for word in ["had", "head", "name", "tour", "pray", "the", "series"] {
            assert!(is_common_word(word), "{word}");
        }
        for word in ["priya", "niamh", "tauri", "kubernetes", "heed", ""] {
            assert!(!is_common_word(word), "{word}");
        }
    }
}

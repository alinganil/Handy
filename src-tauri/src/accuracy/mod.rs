//! Transcript accuracy: deterministic clean-up of what speech models write,
//! and the benchmark that decides which of it ships.

#[cfg(test)]
mod bench;
pub mod itn;
pub mod vocabulary;

/// Accuracy steps of transcript post-processing. All on in the app; the
/// benchmark switches them off one at a time to measure each.
#[derive(Clone, Copy, Debug)]
pub struct Stages {
    /// Fuzzy custom-word correction leaves frequent English words alone.
    pub protect_common_words: bool,
    /// Spoken numbers, dates, money, emails and URLs to written form
    /// (English output only).
    pub itn: bool,
}

impl Default for Stages {
    fn default() -> Self {
        Self {
            protect_common_words: true,
            itn: true,
        }
    }
}

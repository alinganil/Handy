//! Checking a model file on disk against what the catalog says it is.

use super::ModelManager;
use crate::catalog::FileDigest;
use std::path::Path;

/// The result of checking a model file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileCheck {
    /// Size and hash match the catalog.
    Intact,
    /// Exists, but nothing to compare it against (a custom model, or a
    /// legacy download without a hash).
    Unverified,
    /// Not there (deleted outside Heed, or an unmounted volume).
    Missing,
    /// Wrong size or hash: a damaged or tampered file. Says which.
    Corrupt(String),
}

/// Checks `path` against `digest`: the size first (free), then the SHA-256
/// (a few seconds for a large model). `expected_sha256` alone covers legacy
/// URL models, whose catalog entry has a hash but no size. Blocking.
pub fn check_file(
    path: &Path,
    digest: Option<&FileDigest>,
    expected_sha256: Option<&str>,
) -> FileCheck {
    let Ok(metadata) = path.metadata() else {
        return FileCheck::Missing;
    };
    if !metadata.is_file() {
        return FileCheck::Missing;
    }
    if let Some(digest) = digest {
        if metadata.len() != digest.size_bytes {
            return FileCheck::Corrupt(format!(
                "size is {} bytes, expected {}",
                metadata.len(),
                digest.size_bytes
            ));
        }
    }
    let Some(expected) = digest.map(|d| d.sha256.as_str()).or(expected_sha256) else {
        return FileCheck::Unverified;
    };
    match ModelManager::compute_sha256(path) {
        Ok(actual) if actual.eq_ignore_ascii_case(expected) => FileCheck::Intact,
        Ok(actual) => FileCheck::Corrupt(format!("SHA-256 is {actual}, expected {expected}")),
        // Unreadable now (permissions, I/O error): don't call it corrupt and
        // delete it on a guess.
        Err(_) => FileCheck::Unverified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::fs;

    fn digest_of(data: &[u8]) -> FileDigest {
        FileDigest {
            size_bytes: data.len() as u64,
            sha256: format!("{:x}", Sha256::digest(data)),
        }
    }

    #[test]
    fn intact_file_passes() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("m.gguf");
        fs::write(&path, b"model bytes").unwrap();
        assert_eq!(
            check_file(&path, Some(&digest_of(b"model bytes")), None),
            FileCheck::Intact
        );
    }

    #[test]
    fn wrong_size_is_corrupt_without_hashing() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("m.gguf");
        fs::write(&path, b"truncated").unwrap();
        let check = check_file(&path, Some(&digest_of(b"model bytes, all of them")), None);
        assert!(
            matches!(check, FileCheck::Corrupt(ref why) if why.contains("size")),
            "{check:?}"
        );
    }

    #[test]
    fn same_size_different_bytes_is_corrupt() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("m.gguf");
        fs::write(&path, b"model bytez").unwrap();
        let check = check_file(&path, Some(&digest_of(b"model bytes")), None);
        assert!(
            matches!(check, FileCheck::Corrupt(ref why) if why.contains("SHA-256")),
            "{check:?}"
        );
    }

    #[test]
    fn a_legacy_hash_alone_is_checked() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("m.bin");
        fs::write(&path, b"ggml").unwrap();
        let good = format!("{:x}", Sha256::digest(b"ggml"));
        assert_eq!(check_file(&path, None, Some(&good)), FileCheck::Intact);
        assert!(matches!(
            check_file(&path, None, Some(&"0".repeat(64))),
            FileCheck::Corrupt(_)
        ));
    }

    #[test]
    fn missing_and_unverifiable_files() {
        let dir = tempfile::TempDir::new().unwrap();
        assert_eq!(
            check_file(&dir.path().join("gone.gguf"), None, None),
            FileCheck::Missing
        );
        let path = dir.path().join("custom.gguf");
        fs::write(&path, b"mine").unwrap();
        assert_eq!(check_file(&path, None, None), FileCheck::Unverified);
    }
}

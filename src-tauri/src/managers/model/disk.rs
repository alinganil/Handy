//! Free-space checks before a model download.
//!
//! A download that runs out of disk halfway wastes the user's bandwidth and
//! leaves a partial behind, so it is refused up front when the volume can't
//! hold it.

use std::path::Path;

/// Headroom on top of the bytes still to fetch: 10% of the file's size, for
/// the filesystem's own overhead and whatever else is writing meanwhile.
const HEADROOM_PERCENT: u64 = 10;

/// Bytes a download needs free: what is still to fetch, plus headroom.
/// `already` is what an earlier attempt left in its resumable partial.
pub(super) fn required_bytes(size: u64, already: u64) -> u64 {
    size.saturating_sub(already)
        .saturating_add(size.saturating_mul(HEADROOM_PERCENT) / 100)
}

/// How many bytes short the volume is for a download of `size` with
/// `already` of it on disk, or `None` when it fits.
pub(super) fn shortfall(size: u64, already: u64, available: u64) -> Option<u64> {
    let required = required_bytes(size, already);
    (available < required).then(|| required - available)
}

/// Bytes available to this user on the volume holding `path`. The path
/// doesn't have to exist yet (a fresh Hugging Face cache): its nearest
/// existing ancestor is asked instead. `None` when it can't be read, in
/// which case the caller skips the check rather than block a download.
pub(super) fn available_bytes(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    platform::available_bytes(existing)
}

#[cfg(unix)]
mod platform {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    pub(super) fn available_bytes(path: &Path) -> Option<u64> {
        let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: `c_path` is a valid NUL-terminated string and `stat` is a
        // zeroed struct statvfs only writes into.
        let stat = unsafe {
            let mut stat: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(c_path.as_ptr(), &mut stat) == 0).then_some(stat)?
        };
        #[allow(clippy::unnecessary_cast)] // the field widths differ by platform
        let bytes = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
        Some(bytes)
    }
}

#[cfg(windows)]
mod platform {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }

    pub(super) fn available_bytes(path: &Path) -> Option<u64> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free_to_caller = 0u64;
        // SAFETY: `wide` is NUL-terminated; the out pointers are valid for
        // the call and the API accepts null for the totals it doesn't fill.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_to_caller,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free_to_caller)
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use std::path::Path;

    pub(super) fn available_bytes(_path: &Path) -> Option<u64> {
        None
    }
}

/// A byte count as GB with one decimal, for log lines and notice details.
pub(super) fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_000_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    #[test]
    fn requires_the_remaining_bytes_plus_ten_percent_of_the_file() {
        assert_eq!(required_bytes(GB, 0), GB + GB / 10);
        // A resumed download only needs the rest, but keeps the headroom.
        assert_eq!(required_bytes(GB, GB / 2), GB / 2 + GB / 10);
        // A partial at (or past) full size needs only the headroom.
        assert_eq!(required_bytes(GB, 2 * GB), GB / 10);
    }

    #[test]
    fn shortfall_is_reported_only_when_it_doesnt_fit() {
        assert_eq!(shortfall(GB, 0, 2 * GB), None);
        assert_eq!(shortfall(GB, 0, GB + GB / 10), None);
        assert_eq!(shortfall(GB, 0, GB), Some(GB / 10));
        assert_eq!(shortfall(GB, 0, 0), Some(GB + GB / 10));
        assert_eq!(shortfall(GB, GB / 2, GB), None);
    }

    #[test]
    fn a_missing_directory_asks_its_nearest_ancestor() {
        let dir = tempfile::TempDir::new().unwrap();
        let missing = dir.path().join("not/yet/created");
        assert!(available_bytes(&missing).is_some_and(|b| b > 0));
    }

    #[test]
    fn gigabytes_reads_naturally() {
        assert_eq!(gigabytes(1_500_000_000), "1.5 GB");
        assert_eq!(gigabytes(0), "0.0 GB");
    }
}

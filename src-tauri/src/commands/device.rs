//! What Heed costs the machine it runs on: the memory the app and its loaded
//! model hold, and the disk its models, recordings and history take.
//!
//! The model runs in a separate worker process (see `engine_supervisor`), so
//! its memory is read from Heed's child processes rather than from Heed
//! itself. Every figure is best effort: a reading the platform won't give is
//! `None`, and the UI falls back to an estimate or leaves it out.

use crate::managers::cloud_stt;
use crate::managers::model::ModelManager;
use crate::managers::transcription::TranscriptionManager;
use crate::settings::get_settings;
use serde::Serialize;
use specta::Type;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, State};

/// Memory use, in bytes.
#[derive(Serialize, Type, Debug, Clone)]
pub struct DeviceUsage {
    /// Physical memory installed.
    pub total_memory: Option<u64>,
    /// Heed's own process: the window, audio and everything but the model.
    pub app_memory: Option<u64>,
    /// Heed's worker processes, which hold the model while it's loaded.
    pub engine_memory: Option<u64>,
    /// The model the worker holds now, if any.
    pub loaded_model_id: Option<String>,
    /// That model's size on disk: an estimate of its memory where the
    /// platform can't report `engine_memory`.
    pub loaded_model_size: Option<u64>,
}

/// One downloaded model's footprint on disk.
#[derive(Serialize, Type, Debug, Clone)]
pub struct ModelStorage {
    pub id: String,
    pub name: String,
    pub bytes: u64,
}

/// Disk use, in bytes.
#[derive(Serialize, Type, Debug, Clone)]
pub struct StorageUsage {
    /// Downloaded models, largest first.
    pub models: Vec<ModelStorage>,
    /// Kept dictation audio and meeting recordings.
    pub recordings: u64,
    /// The history and meetings databases.
    pub history: u64,
    /// Space left on the volume that holds Heed's data.
    pub free: Option<u64>,
    /// That volume's capacity.
    pub volume_total: Option<u64>,
}

/// Memory Heed and its loaded model are using. Cheap enough to call when a
/// panel opens or the model state changes.
#[tauri::command]
#[specta::specta]
pub fn get_device_usage(
    model_manager: State<Arc<ModelManager>>,
    transcription_manager: State<Arc<TranscriptionManager>>,
) -> DeviceUsage {
    let loaded_model_id = transcription_manager.get_current_model();
    let loaded_model_size = loaded_model_id
        .as_deref()
        .and_then(|id| model_manager.get_model_path(id).ok())
        .map(|path| disk_size(&path));
    let pid = std::process::id();
    // Only a worker holding a model counts: one that briefly lists devices
    // with no model loaded isn't the model's memory.
    let engine_memory = if loaded_model_id.is_some() {
        platform::child_memory(pid)
    } else {
        Some(0)
    };
    DeviceUsage {
        total_memory: crate::utils::total_memory_bytes(),
        app_memory: platform::process_memory(pid),
        engine_memory,
        loaded_model_id,
        loaded_model_size,
    }
}

/// Disk Heed's data takes, and the space left beside it. Walks the
/// recordings folders, so it runs off the async workers.
#[tauri::command]
#[specta::specta]
pub async fn get_storage_usage(
    app: AppHandle,
    model_manager: State<'_, Arc<ModelManager>>,
) -> Result<StorageUsage, String> {
    let data_dir = crate::portable::app_data_dir(&app).map_err(|e| e.to_string())?;
    let models: Vec<(String, String, std::path::PathBuf)> = model_manager
        .get_available_models()
        .into_iter()
        .filter(|m| m.is_downloaded)
        .filter_map(|m| {
            let path = model_manager.get_model_path(&m.id).ok()?;
            Some((m.id, m.name, path))
        })
        .collect();

    tauri::async_runtime::spawn_blocking(move || {
        let mut models: Vec<ModelStorage> = models
            .into_iter()
            .map(|(id, name, path)| ModelStorage {
                id,
                name,
                bytes: disk_size(&path),
            })
            .filter(|m| m.bytes > 0)
            .collect();
        models.sort_by(|a, b| b.bytes.cmp(&a.bytes));

        let recordings =
            disk_size(&data_dir.join("recordings")) + disk_size(&data_dir.join("meetings"));
        let history = ["history.db", "meetings.db"]
            .iter()
            .flat_map(|db| ["", "-wal", "-shm"].map(|suffix| format!("{db}{suffix}")))
            .map(|name| disk_size(&data_dir.join(name)))
            .sum();
        let (free, volume_total) = platform::volume_space(&data_dir).unzip();

        StorageUsage {
            models,
            recordings,
            history,
            free,
            volume_total,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Starts loading the selected model in the background, as a dictation
/// would. Progress arrives as `model-state-changed` events. An online model
/// has nothing to load, so this does nothing for one.
#[tauri::command]
#[specta::specta]
pub fn load_selected_model(
    app: AppHandle,
    transcription_manager: State<Arc<TranscriptionManager>>,
) -> Result<(), String> {
    let selected = get_settings(&app).selected_model;
    if selected.is_empty() {
        return Err("No model selected".to_string());
    }
    if cloud_stt::is_cloud_id(&selected) {
        return Ok(());
    }
    transcription_manager.ensure_model_unlocked()?;
    transcription_manager.initiate_model_load(false);
    Ok(())
}

/// Bytes a file or folder takes, following links (models in the Hugging Face
/// cache are links to blobs). Anything unreadable counts as empty.
fn disk_size(path: &Path) -> u64 {
    // Deep enough for any model or recordings layout, shallow enough that a
    // link cycle can't run away.
    const MAX_DEPTH: usize = 8;
    fn walk(path: &Path, depth: usize) -> u64 {
        let Ok(meta) = fs::metadata(path) else {
            return 0;
        };
        if meta.is_file() {
            return meta.len();
        }
        if !meta.is_dir() || depth >= MAX_DEPTH {
            return 0;
        }
        fs::read_dir(path)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| walk(&entry.path(), depth + 1))
                    .sum()
            })
            .unwrap_or(0)
    }
    walk(path, 0)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{c_int, c_void};
    use std::path::Path;

    /// `proc_listpids` filter: processes whose parent is the given pid.
    const PROC_PPID_ONLY: u32 = 6;

    extern "C" {
        /// libproc; returns the bytes of pids written to `buffer`.
        fn proc_listpids(kind: u32, typeinfo: u32, buffer: *mut c_void, buffersize: c_int)
            -> c_int;
    }

    /// The process's physical footprint: what Activity Monitor shows as its
    /// memory, including GPU buffers on Apple silicon's unified memory.
    pub fn process_memory(pid: u32) -> Option<u64> {
        // SAFETY: zeroed is a valid rusage_info_v2 (plain integers).
        let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        // SAFETY: the buffer is a rusage_info_v2, matching RUSAGE_INFO_V2.
        let rc = unsafe {
            libc::proc_pid_rusage(
                pid as c_int,
                libc::RUSAGE_INFO_V2,
                (&mut info as *mut libc::rusage_info_v2).cast(),
            )
        };
        (rc == 0).then_some(info.ri_phys_footprint)
    }

    pub fn child_memory(pid: u32) -> Option<u64> {
        let mut pids = [0 as c_int; 64];
        // SAFETY: the buffer and its byte length describe `pids`.
        let bytes = unsafe {
            proc_listpids(
                PROC_PPID_ONLY,
                pid,
                pids.as_mut_ptr().cast(),
                std::mem::size_of_val(&pids) as c_int,
            )
        };
        if bytes < 0 {
            return None;
        }
        let count = (bytes as usize / std::mem::size_of::<c_int>()).min(pids.len());
        Some(
            pids[..count]
                .iter()
                .filter(|&&child| child > 0)
                .filter_map(|&child| process_memory(child as u32))
                .sum(),
        )
    }

    pub fn volume_space(path: &Path) -> Option<(u64, u64)> {
        super::statvfs_space(path)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::fs;
    use std::path::Path;

    /// Resident set size, from `/proc/<pid>/status`.
    pub fn process_memory(pid: u32) -> Option<u64> {
        let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb * 1024)
    }

    pub fn child_memory(pid: u32) -> Option<u64> {
        let entries = fs::read_dir("/proc").ok()?;
        Some(
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
                .filter(|&child| parent_of(child) == Some(pid))
                .filter_map(process_memory)
                .sum(),
        )
    }

    fn parent_of(pid: u32) -> Option<u32> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name in parentheses may hold spaces; the fields after it don't.
        let rest = &stat[stat.rfind(')')? + 1..];
        rest.split_whitespace().nth(1)?.parse().ok()
    }

    pub fn volume_space(path: &Path) -> Option<(u64, u64)> {
        super::statvfs_space(path)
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

    // Process memory needs PSAPI, which Heed doesn't link; the UI estimates
    // the model's memory from its size on disk instead.
    pub fn process_memory(_pid: u32) -> Option<u64> {
        None
    }

    pub fn child_memory(_pid: u32) -> Option<u64> {
        None
    }

    pub fn volume_space(path: &Path) -> Option<(u64, u64)> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        // SAFETY: `wide` is NUL-terminated and the out-pointers are valid.
        let ok =
            unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut total_free) };
        (ok != 0).then_some((free, total))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use std::path::Path;

    pub fn process_memory(_pid: u32) -> Option<u64> {
        None
    }
    pub fn child_memory(_pid: u32) -> Option<u64> {
        None
    }
    pub fn volume_space(_path: &Path) -> Option<(u64, u64)> {
        None
    }
}

/// Space available to Heed and the capacity of the volume holding `path`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn statvfs_space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: zeroed is a valid statvfs (plain integers).
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `stat` is writable.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let block = stat.f_frsize as u64;
    Some((stat.f_bavail as u64 * block, stat.f_blocks as u64 * block))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_size_sums_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.bin"), [0u8; 100]).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub").join("b.bin"), [0u8; 23]).unwrap();
        assert_eq!(disk_size(dir.path()), 123);
        assert_eq!(disk_size(&dir.path().join("a.bin")), 100);
        assert_eq!(disk_size(&dir.path().join("missing")), 0);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn reads_this_machine() {
        let total = crate::utils::total_memory_bytes().expect("total memory");
        let own = platform::process_memory(std::process::id()).expect("own memory");
        assert!(own > 0 && own < total);
        let (free, capacity) = platform::volume_space(Path::new("/")).expect("volume");
        assert!(free <= capacity && capacity > 0);

        // A child process is counted, the way the model's worker is.
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let children = platform::child_memory(std::process::id()).expect("children");
        child.kill().ok();
        child.wait().ok();
        assert!(children > 0);
    }
}

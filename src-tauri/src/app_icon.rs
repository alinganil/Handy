//! Icons for the apps dictations went into, shown next to them in the UI.
//! Rendered once per app and cached in memory and under the app cache dir.

use base64::Engine;
use log::warn;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Rendered icons as data URLs, or `None` for apps with no icon to show.
static MEMORY: LazyLock<Mutex<HashMap<String, Option<String>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Re-render after this long so an app's new icon shows up eventually.
const DISK_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A file name for an app id, or `None` for one that can't be an app id.
fn file_stem(app_id: &str) -> Option<String> {
    let valid = !app_id.is_empty()
        && app_id.len() <= 255
        && !app_id.starts_with('.')
        && app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    valid.then(|| app_id.to_string())
}

fn data_url(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

fn read_fresh(path: &Path) -> Option<Vec<u8>> {
    let age = fs::metadata(path).ok()?.modified().ok()?.elapsed().ok()?;
    if age > DISK_MAX_AGE {
        return None;
    }
    fs::read(path).ok()
}

fn cache_dir(app: &AppHandle) -> Option<PathBuf> {
    match app.path().app_cache_dir() {
        Ok(dir) => Some(dir.join("app-icons")),
        Err(e) => {
            warn!("No cache dir for app icons: {e}");
            None
        }
    }
}

/// Looks in the disk cache, then renders. Blocking.
fn load(dir: Option<&Path>, app_id: &str) -> Option<String> {
    let stem = file_stem(app_id)?;
    let path = dir.map(|d| d.join(format!("{stem}.png")));
    if let Some(png) = path.as_deref().and_then(read_fresh) {
        return Some(data_url(&png));
    }

    let png = platform::render_png(app_id)?;
    if let Some(path) = &path {
        let written = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(path, &png));
        if let Err(e) = written {
            warn!("Failed to cache the icon for {app_id}: {e}");
        }
    }
    Some(data_url(&png))
}

/// The icon of the app with this id as a PNG data URL, or `None` when the
/// app isn't installed or the platform has no icons to give.
#[tauri::command]
#[specta::specta]
pub async fn get_app_icon(app: AppHandle, app_id: String) -> Result<Option<String>, String> {
    let cached = MEMORY
        .lock()
        .map_err(|e| e.to_string())?
        .get(&app_id)
        .cloned();
    if let Some(icon) = cached {
        return Ok(icon);
    }

    let dir = cache_dir(&app);
    let id = app_id.clone();
    let icon = tauri::async_runtime::spawn_blocking(move || load(dir.as_deref(), &id))
        .await
        .map_err(|e| e.to_string())?;
    MEMORY
        .lock()
        .map_err(|e| e.to_string())?
        .insert(app_id, icon.clone());
    Ok(icon)
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::autoreleasepool;
    use objc2::AllocAnyThread;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace,
        NSGraphicsContext, NSWorkspace,
    };
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    /// 64×64 points at 2x.
    const POINTS: f64 = 64.0;
    const PIXELS: isize = 128;

    /// The app's Finder icon as PNG bytes. Safe to call off the main thread:
    /// it only draws into its own bitmap context.
    pub fn render_png(bundle_id: &str) -> Option<Vec<u8>> {
        autoreleasepool(|_| {
            let workspace = NSWorkspace::sharedWorkspace();
            let url =
                workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
            let path = url.path()?;
            let icon = workspace.iconForFile(&path);

            // SAFETY: null planes ask AppKit to allocate the buffer; the
            // remaining arguments describe a valid 8-bit RGBA bitmap.
            let rep = unsafe {
                NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                    NSBitmapImageRep::alloc(),
                    std::ptr::null_mut(),
                    PIXELS,
                    PIXELS,
                    8,
                    4,
                    true,
                    false,
                    NSDeviceRGBColorSpace,
                    0,
                    0,
                )
            }?;
            rep.setSize(NSSize::new(POINTS, POINTS));

            let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
            NSGraphicsContext::saveGraphicsState_class();
            NSGraphicsContext::setCurrentContext(Some(&context));
            icon.drawInRect_fromRect_operation_fraction(
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(POINTS, POINTS)),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
                NSCompositingOperation::Copy,
                1.0,
            );
            context.flushGraphics();
            NSGraphicsContext::restoreGraphicsState_class();

            // SAFETY: an empty properties dictionary is always valid.
            let png = unsafe {
                rep.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            }?;
            Some(png.to_vec())
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn render_png(_app_id: &str) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_ids_become_file_names() {
        assert_eq!(
            file_stem("com.tinyspeck.slackmacgap").as_deref(),
            Some("com.tinyspeck.slackmacgap")
        );
        assert_eq!(file_stem("Code.exe").as_deref(), Some("Code.exe"));
        assert_eq!(file_stem(""), None);
        assert_eq!(file_stem("../etc/passwd"), None);
        assert_eq!(file_stem("a/b"), None);
        assert_eq!(file_stem(".hidden"), None);
    }
}

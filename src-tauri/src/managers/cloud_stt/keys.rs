//! API keys for online providers, kept in the OS credential store: Keychain
//! on macOS, Credential Manager on Windows, Secret Service on Linux. A Linux
//! desktop without Secret Service falls back to a separate store file, and
//! the UI says so. Keys are never sent to the frontend.

use log::warn;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use tauri::AppHandle;
use tauri_plugin_store::StoreExt;

use super::{CloudProvider, CloudSttError};

const SERVICE: &str = "io.github.alinganil.heed";
/// Used only where the OS credential store is unavailable.
const FALLBACK_STORE: &str = "cloud_stt_keys.json";

/// Where API keys are kept on this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum KeyStorage {
    /// The OS credential store.
    Keychain,
    /// A file in the app's data folder, because no credential store is
    /// running (some Linux desktops).
    AppData,
}

fn account(provider: CloudProvider) -> String {
    format!("stt:{}", provider.slug())
}

/// Storage the keys can live in.
trait Backend {
    fn get(&self, provider: CloudProvider) -> Result<Option<String>, CloudSttError>;
    fn set(&self, provider: CloudProvider, key: &str) -> Result<(), CloudSttError>;
    fn delete(&self, provider: CloudProvider) -> Result<(), CloudSttError>;
}

struct Keyring;

fn keyring_error(e: keyring::Error) -> CloudSttError {
    CloudSttError::KeyStore {
        detail: e.to_string(),
    }
}

impl Keyring {
    fn entry(provider: CloudProvider) -> Result<keyring::Entry, CloudSttError> {
        keyring::Entry::new(SERVICE, &account(provider)).map_err(keyring_error)
    }
}

impl Backend for Keyring {
    fn get(&self, provider: CloudProvider) -> Result<Option<String>, CloudSttError> {
        match Self::entry(provider)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keyring_error(e)),
        }
    }

    fn set(&self, provider: CloudProvider, key: &str) -> Result<(), CloudSttError> {
        Self::entry(provider)?
            .set_password(key)
            .map_err(keyring_error)
    }

    fn delete(&self, provider: CloudProvider) -> Result<(), CloudSttError> {
        match Self::entry(provider)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keyring_error(e)),
        }
    }
}

struct AppDataFile<'a>(&'a AppHandle);

impl AppDataFile<'_> {
    fn store(
        &self,
    ) -> Result<std::sync::Arc<tauri_plugin_store::Store<tauri::Wry>>, CloudSttError> {
        self.0
            .store(FALLBACK_STORE)
            .map_err(|e| CloudSttError::KeyStore {
                detail: e.to_string(),
            })
    }

    fn save(store: &tauri_plugin_store::Store<tauri::Wry>) -> Result<(), CloudSttError> {
        store.save().map_err(|e| CloudSttError::KeyStore {
            detail: e.to_string(),
        })
    }
}

impl Backend for AppDataFile<'_> {
    fn get(&self, provider: CloudProvider) -> Result<Option<String>, CloudSttError> {
        Ok(self
            .store()?
            .get(account(provider))
            .and_then(|v| v.as_str().map(str::to_string)))
    }

    fn set(&self, provider: CloudProvider, key: &str) -> Result<(), CloudSttError> {
        let store = self.store()?;
        store.set(
            account(provider),
            serde_json::Value::String(key.to_string()),
        );
        Self::save(&store)
    }

    fn delete(&self, provider: CloudProvider) -> Result<(), CloudSttError> {
        let store = self.store()?;
        store.delete(account(provider));
        Self::save(&store)
    }
}

/// Whether the OS credential store works here. macOS and Windows always have
/// one; on Linux it needs a running Secret Service. Checked once per launch.
pub fn storage() -> KeyStorage {
    static STORAGE: OnceLock<KeyStorage> = OnceLock::new();
    *STORAGE.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return KeyStorage::Keychain;
        }
        let probe = keyring::Entry::new(SERVICE, "stt:probe").and_then(|e| e.get_password());
        match probe {
            Ok(_) | Err(keyring::Error::NoEntry) => KeyStorage::Keychain,
            Err(e) => {
                warn!(
                    "No OS credential store ({e}); online model keys go in the app's data folder"
                );
                KeyStorage::AppData
            }
        }
    })
}

/// Keys read this launch, so the credential store (which may prompt) is
/// asked at most once per provider.
fn cache() -> &'static Mutex<HashMap<CloudProvider, Option<String>>> {
    static CACHE: OnceLock<Mutex<HashMap<CloudProvider, Option<String>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn with_backend<T>(
    app: &AppHandle,
    f: impl FnOnce(&dyn Backend) -> Result<T, CloudSttError>,
) -> Result<T, CloudSttError> {
    match storage() {
        KeyStorage::Keychain => f(&Keyring),
        KeyStorage::AppData => f(&AppDataFile(app)),
    }
}

/// The provider's key, if one is saved.
pub fn get(app: &AppHandle, provider: CloudProvider) -> Result<Option<String>, CloudSttError> {
    if let Some(cached) = cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&provider)
    {
        return Ok(cached.clone());
    }
    let key = with_backend(app, |b| b.get(provider))?.filter(|k| !k.trim().is_empty());
    cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(provider, key.clone());
    Ok(key)
}

pub fn has(app: &AppHandle, provider: CloudProvider) -> bool {
    get(app, provider).is_ok_and(|key| key.is_some())
}

/// Saves the key; an empty one clears it.
pub fn set(app: &AppHandle, provider: CloudProvider, key: &str) -> Result<(), CloudSttError> {
    let key = key.trim();
    if key.is_empty() {
        return clear(app, provider);
    }
    with_backend(app, |b| b.set(provider, key))?;
    cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(provider, Some(key.to_string()));
    Ok(())
}

pub fn clear(app: &AppHandle, provider: CloudProvider) -> Result<(), CloudSttError> {
    with_backend(app, |b| b.delete(provider))?;
    cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(provider, None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_are_namespaced_per_provider() {
        assert_eq!(account(CloudProvider::OpenAi), "stt:openai");
        assert_eq!(account(CloudProvider::ElevenLabs), "stt:elevenlabs");
        assert_eq!(account(CloudProvider::Custom), "stt:custom");
    }

    #[test]
    fn desktop_platforms_use_the_os_store() {
        if !cfg!(target_os = "linux") {
            assert_eq!(storage(), KeyStorage::Keychain);
        }
    }
}

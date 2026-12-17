//! OS credential-store management for AI provider API keys via `keyring-core`.
//!
//! All user-configured API keys are stored in a single JSON map inside the operating system's
//! native credential store (`service = "app.polyglot"`, `user = "ai_provider_api_keys"`) and
//! are never written to plain-text configuration files on disk.

use anyhow::{Context, Result, anyhow};
use genai::adapter::AdapterKind;
use genai::resolver::{AuthData, AuthResolver};
use genai::{Client, ModelIden};
use keyring_core::{CredentialStore, Entry, Error as KeyringError};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, RwLock};
use tracing::warn;

/// Process-wide shared platform [`KeyStore`] so opening additional windows reuses the already
/// unlocked in-memory credentials instead of prompting the OS keyring / Touch ID again.
static SHARED_PLATFORM_KEYSTORE: Mutex<Option<Arc<KeyStore>>> = Mutex::new(None);

/// Service identifier registered in the OS credential store.
pub const KEYRING_SERVICE: &str = "app.polyglot";
/// Entry username holding the JSON map of provider API keys.
pub const KEYRING_USER: &str = "ai_provider_api_keys";

/// Where a provider's active API key is currently sourced from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    /// Stored securely in the OS credential store via Polyglot Settings.
    Keyring,
    /// Inherited from the process environment (e.g. `OPENAI_API_KEY`).
    Env,
    /// Not configured anywhere.
    None,
}

/// Thread-safe facade over the OS credential store + in-memory cache for AI provider API keys.
pub struct KeyStore {
    store: Option<Arc<CredentialStore>>,
    require_user_presence: bool,
    cache: RwLock<BTreeMap<String, String>>,
    backend_error: Option<String>,
}

impl KeyStore {
    /// Returns the process-wide native OS credential store for the current platform, initializing
    /// it and loading any previously saved provider API keys into memory on first use.
    ///
    /// Subsequent calls (for example, when opening additional windows in the same process) reuse
    /// the same [`Arc<KeyStore>`] so the user is not prompted to re-authenticate with the OS
    /// keyring / Touch ID for every window, and key updates in one window are immediately visible
    /// to all other windows.
    ///
    /// On macOS this uses the Data Protection Keychain with `require-user-presence`
    /// (`kSecAccessControlUserPresence`) so biometric / Touch ID authentication is used.
    ///
    /// If the platform credential store is unavailable (for example, an unsigned macOS binary
    /// lacking Data Protection Keychain entitlements, or a headless Linux session without a
    /// Secret Service daemon), initialization degrades gracefully to env-var-only mode while
    /// recording [`Self::backend_error`] for display in Settings.
    pub fn init_platform() -> Arc<Self> {
        Self::get_or_init_shared(&SHARED_PLATFORM_KEYSTORE, create_platform_store)
    }

    fn get_or_init_shared(
        slot: &Mutex<Option<Arc<Self>>>,
        factory: impl FnOnce() -> Result<(Arc<CredentialStore>, bool)>,
    ) -> Arc<Self> {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_ref() {
            return Arc::clone(existing);
        }

        let ks = match factory() {
            Ok((store, require_user_presence)) => {
                keyring_core::set_default_store(store.clone());
                Arc::new(Self::from_store_with_policy(store, require_user_presence))
            }
            Err(err) => {
                warn!(error = %err, "OS credential store unavailable; falling back to env vars only");
                Arc::new(Self {
                    store: None,
                    require_user_presence: false,
                    cache: RwLock::new(BTreeMap::new()),
                    backend_error: Some(err.to_string()),
                })
            }
        };

        // Cache when initialization succeeded (including empty keyring / `NoEntry`) or when the
        // backend itself is unavailable. If reading from an available backend failed (e.g. the
        // user dismissed the Touch ID prompt), leave the slot empty so a later attempt can retry.
        if ks.backend_error.is_none() || ks.store.is_none() {
            *guard = Some(Arc::clone(&ks));
        }

        ks
    }

    /// Creates an isolated in-memory [`KeyStore`] that never prompts the OS keychain or touches
    /// persisted user credentials (used by isolated test runs in debug builds).
    #[cfg(debug_assertions)]
    pub fn init_in_memory() -> Arc<Self> {
        let store: Option<Arc<CredentialStore>> = keyring_core::mock::Store::new()
            .ok()
            .map(|s| s as Arc<CredentialStore>);
        Arc::new(Self {
            store,
            require_user_presence: false,
            cache: RwLock::new(BTreeMap::new()),
            backend_error: None,
        })
    }

    /// Creates a [`KeyStore`] backed by an explicit [`CredentialStore`] (used by isolated unit
    /// tests with `keyring_core::mock::Store`).
    #[cfg(test)]
    pub fn from_store(store: Arc<CredentialStore>) -> Self {
        Self::from_store_with_policy(store, false)
    }

    fn from_store_with_policy(store: Arc<CredentialStore>, require_user_presence: bool) -> Self {
        let (initial_map, load_err) = match load_map_from_store(&store, require_user_presence) {
            Ok(map) => (map, None),
            Err(err) => {
                warn!(error = %err, "failed to read saved API keys from OS credential store");
                (BTreeMap::new(), Some(err.to_string()))
            }
        };
        Self {
            store: Some(store),
            require_user_presence,
            cache: RwLock::new(initial_map),
            backend_error: load_err,
        }
    }

    /// Returns a human-readable error if the OS credential store could not be initialized.
    pub fn backend_error(&self) -> Option<&str> {
        self.backend_error.as_deref()
    }

    /// Returns `true` when the OS credential store is active and writable.
    pub fn is_available(&self) -> bool {
        self.store.is_some()
    }

    /// Saves or replaces an API key for `env_name` (e.g. `"ANTHROPIC_API_KEY"`) in the OS keyring.
    pub fn set_key(&self, env_name: &str, raw_value: &str) -> Result<()> {
        let value = raw_value.trim();
        if value.is_empty() {
            return self.remove_key(env_name);
        }
        let store = self.store.as_ref().ok_or_else(|| {
            anyhow!(
                "{}",
                self.backend_error
                    .as_deref()
                    .unwrap_or("OS credential store is unavailable")
            )
        })?;

        let mut next = self.snapshot();
        next.insert(env_name.to_string(), value.to_string());
        persist_map_to_store(store, self.require_user_presence, &next)?;
        *self.cache.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    /// Removes a previously saved API key for `env_name` from the OS keyring.
    pub fn remove_key(&self, env_name: &str) -> Result<()> {
        let store = self.store.as_ref().ok_or_else(|| {
            anyhow!(
                "{}",
                self.backend_error
                    .as_deref()
                    .unwrap_or("OS credential store is unavailable")
            )
        })?;

        let mut next = self.snapshot();
        next.remove(env_name);
        persist_map_to_store(store, self.require_user_presence, &next)?;
        *self.cache.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    /// Returns the keyring-stored key for `env_name`, if any.
    pub fn get_keyring_key(&self, env_name: &str) -> Option<String> {
        self.cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(env_name)
            .cloned()
    }

    /// Returns the keyring-stored key matching `adapter_kind`'s default key environment variable.
    pub fn get_keyring_key_for_adapter(&self, adapter_kind: AdapterKind) -> Option<String> {
        let env_name = adapter_kind.default_key_env_name()?;
        self.get_keyring_key(env_name)
    }

    /// Resolves the effective API key for `env_name`, checking the OS keyring first and
    /// falling back to `env_fn`.
    pub fn resolve_key(
        &self,
        env_name: &str,
        env_fn: impl Fn(&str) -> Option<String>,
    ) -> Option<(String, KeySource)> {
        if let Some(key) = self.get_keyring_key(env_name)
            && !key.trim().is_empty()
        {
            return Some((key, KeySource::Keyring));
        }
        if let Some(key) = env_fn(env_name)
            && !key.trim().is_empty()
        {
            return Some((key, KeySource::Env));
        }
        None
    }

    /// Reports whether `env_name` comes from the OS keyring, an environment variable, or neither.
    pub fn key_source(&self, env_name: &str, env_fn: impl Fn(&str) -> Option<String>) -> KeySource {
        self.resolve_key(env_name, env_fn)
            .map(|(_, src)| src)
            .unwrap_or(KeySource::None)
    }

    fn snapshot(&self) -> BTreeMap<String, String> {
        self.cache.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Builds a `genai::Client` whose [`AuthResolver`] checks the live [`KeyStore`] first
/// and falls back to `genai`'s default environment-variable lookup when no keyring key is saved.
pub fn build_genai_client(keystore: Arc<KeyStore>) -> genai::Result<Client> {
    let auth_resolver = AuthResolver::from_resolver_fn(
        move |model_iden: ModelIden| -> Result<Option<AuthData>, genai::resolver::Error> {
            if let Some(key) = keystore.get_keyring_key_for_adapter(model_iden.adapter_kind) {
                return Ok(Some(AuthData::from_single(key)));
            }
            // Return None so genai falls back to the adapter's default env-var resolution.
            Ok(None)
        },
    );
    Client::builder().with_auth_resolver(auth_resolver).build()
}

fn open_entry(store: &Arc<CredentialStore>, require_user_presence: bool) -> Result<Entry> {
    if require_user_presence {
        let modifiers = HashMap::from([("access-policy", "require-user-presence")]);
        Entry::new_in_store_with_modifiers(store, KEYRING_SERVICE, KEYRING_USER, &modifiers)
            .context("failed to open OS keyring entry with userPresence access policy")
    } else {
        Entry::new_in_store(store, KEYRING_SERVICE, KEYRING_USER)
            .context("failed to open OS keyring entry")
    }
}

fn load_map_from_store(
    store: &Arc<CredentialStore>,
    require_user_presence: bool,
) -> Result<BTreeMap<String, String>> {
    let entry = open_entry(store, require_user_presence)?;
    match entry.get_password() {
        Ok(raw) => {
            if raw.trim().is_empty() {
                return Ok(BTreeMap::new());
            }
            let parsed: BTreeMap<String, String> = serde_json::from_str(&raw)
                .context("failed to parse saved API keys JSON from OS keyring")?;
            Ok(parsed
                .into_iter()
                .filter(|(_, v)| !v.trim().is_empty())
                .collect())
        }
        Err(KeyringError::NoEntry) => Ok(BTreeMap::new()),
        Err(err) => Err(anyhow!("failed to read OS keyring entry: {err}")),
    }
}

fn persist_map_to_store(
    store: &Arc<CredentialStore>,
    require_user_presence: bool,
    map: &BTreeMap<String, String>,
) -> Result<()> {
    let entry = open_entry(store, require_user_presence)?;
    if map.is_empty() {
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(err) => Err(anyhow!("failed to delete OS keyring entry: {err}")),
        }
    } else {
        let serialized =
            serde_json::to_string(map).context("failed to serialize API keys map for keyring")?;
        entry
            .set_password(&serialized)
            .map_err(|err| anyhow!("failed to write OS keyring entry: {err}"))
    }
}

#[cfg(target_os = "macos")]
fn create_platform_store() -> Result<(Arc<CredentialStore>, bool)> {
    let store = apple_native_keyring_store::protected::Store::new().map_err(|err| {
        anyhow!("macOS Data Protection Keychain store failed to initialize: {err}")
    })?;
    Ok((store, true))
}

#[cfg(target_os = "linux")]
fn create_platform_store() -> Result<(Arc<CredentialStore>, bool)> {
    let store = zbus_secret_service_keyring_store::Store::new()
        .map_err(|err| anyhow!("Linux Secret Service store failed to initialize: {err}"))?;
    Ok((store, false))
}

#[cfg(target_os = "windows")]
fn create_platform_store() -> Result<(Arc<CredentialStore>, bool)> {
    let store = windows_native_keyring_store::Store::new()
        .map_err(|err| anyhow!("Windows Credential Manager store failed to initialize: {err}"))?;
    Ok((store, false))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn create_platform_store() -> Result<(Arc<CredentialStore>, bool)> {
    Err(anyhow!(
        "No native OS credential store is configured for this target platform"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keystore_mock_roundtrip_and_env_precedence() {
        let mock_store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let ks = KeyStore::from_store(mock_store.clone());
        assert!(ks.is_available());
        assert!(ks.backend_error().is_none());

        let env_with_openai = |name: &str| -> Option<String> {
            (name == "OPENAI_API_KEY").then(|| "env-openai-key".to_string())
        };

        // Initially: OPENAI comes from env, ANTHROPIC is absent.
        assert_eq!(
            ks.resolve_key("OPENAI_API_KEY", env_with_openai),
            Some(("env-openai-key".to_string(), KeySource::Env))
        );
        assert_eq!(
            ks.key_source("ANTHROPIC_API_KEY", env_with_openai),
            KeySource::None
        );

        // Save both keys to keyring -> keyring takes priority over env.
        ks.set_key("OPENAI_API_KEY", "  kr-openai-key  ").unwrap();
        ks.set_key("ANTHROPIC_API_KEY", "kr-anthropic-key").unwrap();
        assert_eq!(
            ks.resolve_key("OPENAI_API_KEY", env_with_openai),
            Some(("kr-openai-key".to_string(), KeySource::Keyring))
        );
        assert_eq!(
            ks.get_keyring_key_for_adapter(AdapterKind::Anthropic),
            Some("kr-anthropic-key".to_string())
        );

        // Re-opening from the same backing store reloads persisted keys.
        let reloaded = KeyStore::from_store(mock_store.clone());
        assert_eq!(
            reloaded.get_keyring_key("OPENAI_API_KEY").as_deref(),
            Some("kr-openai-key")
        );
        assert_eq!(
            reloaded.get_keyring_key("ANTHROPIC_API_KEY").as_deref(),
            Some("kr-anthropic-key")
        );

        // Removing OPENAI falls back to env; removing ANTHROPIC deletes the keyring entry.
        reloaded.remove_key("OPENAI_API_KEY").unwrap();
        assert_eq!(
            reloaded.resolve_key("OPENAI_API_KEY", env_with_openai),
            Some(("env-openai-key".to_string(), KeySource::Env))
        );
        reloaded.remove_key("ANTHROPIC_API_KEY").unwrap();
        let entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
        assert!(matches!(entry.get_password(), Err(KeyringError::NoEntry)));
    }

    #[test]
    fn shared_keystore_reuses_instance_and_propagates_updates_across_windows() {
        let slot: Mutex<Option<Arc<KeyStore>>> = Mutex::new(None);
        let mock_store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let mut init_calls = 0usize;

        let window1 = KeyStore::get_or_init_shared(&slot, || {
            init_calls += 1;
            Ok((mock_store.clone(), false))
        });
        let window2 = KeyStore::get_or_init_shared(&slot, || {
            init_calls += 1;
            Ok((mock_store.clone(), false))
        });

        assert_eq!(init_calls, 1, "platform store should only be opened once");
        assert!(
            Arc::ptr_eq(&window1, &window2),
            "windows must share the same KeyStore instance"
        );

        window1.set_key("OPENAI_API_KEY", "shared-secret").unwrap();
        assert_eq!(
            window2.get_keyring_key("OPENAI_API_KEY").as_deref(),
            Some("shared-secret")
        );

        window2.remove_key("OPENAI_API_KEY").unwrap();
        assert_eq!(window1.get_keyring_key("OPENAI_API_KEY"), None);
    }
}

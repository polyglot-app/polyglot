//! OS credential-store management via `keyring-core` and `postcard`.
//!
//! All user secrets are stored in a single `postcard`-encoded `HashMap<String, SecretValue>`
//! keyed by URN inside the operating system's native credential store
//! (`service = "app.polyglot"`, `user = "keystore"`) and are never written to plain-text
//! configuration files on disk.
//!
//! AI provider API keys are stored under `urn:polyglot:ai:api-key:<ENV_NAME>` as
//! [`SecretValue::Text`].

use anyhow::{Context, Result, anyhow};
use genai::adapter::AdapterKind;
use genai::resolver::{AuthData, AuthResolver};
use genai::{Client, ModelIden};
use keyring_core::{CredentialStore, Entry, Error as KeyringError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, RwLock};
use tracing::{info, warn};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Process-wide shared platform [`KeyStore`] so opening additional windows reuses the already
/// unlocked in-memory credentials instead of prompting the OS keyring / Touch ID again.
static SHARED_PLATFORM_KEYSTORE: Mutex<Option<Arc<KeyStore>>> = Mutex::new(None);

/// Service identifier registered in the OS credential store.
pub const KEYRING_SERVICE: &str = "app.polyglot";
/// Entry username holding the `postcard`-encoded keystore map.
pub const KEYRING_USER: &str = "keystore";
/// Temporary (Stage 1 migration bridge): legacy entry username holding the old JSON API keys map.
const LEGACY_KEYRING_USER: &str = "ai_provider_api_keys";

/// URN prefix for AI provider API keys stored in the keystore.
pub const AI_API_KEY_URN_PREFIX: &str = "urn:polyglot:ai:api-key:";

/// Builds the canonical keystore URN for an AI provider API key environment variable.
pub fn api_key_urn(env_name: &str) -> String {
    format!("{AI_API_KEY_URN_PREFIX}{env_name}")
}

/// Typed secret payload stored in the keystore under a URN key.
///
/// Variant order is part of the `postcard` wire format; append new variants at the end.
/// Memory is zeroed automatically when dropped via [`ZeroizeOnDrop`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub enum SecretValue {
    /// UTF-8 text secret (for example an API key or bearer token).
    Text(String),
    /// Raw binary secret (for example a private key or certificate blob).
    Bytes(Vec<u8>),
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(_) => f.write_str("SecretValue::Text(<redacted>)"),
            Self::Bytes(bytes) => write!(f, "SecretValue::Bytes(<{} bytes>)", bytes.len()),
        }
    }
}

impl SecretValue {
    /// Returns the inner string slice if this value is [`Self::Text`].
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.as_str()),
            Self::Bytes(_) => None,
        }
    }

    /// Returns `true` when the secret payload contains no meaningful data.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.trim().is_empty(),
            Self::Bytes(bytes) => bytes.is_empty(),
        }
    }
}

/// Enforces format invariants on keystore entries: all AI API key URNs must store
/// [`SecretValue::Text`].
fn validate_entry(urn: &str, value: &SecretValue) -> Result<()> {
    if urn.starts_with(AI_API_KEY_URN_PREFIX) && !matches!(value, SecretValue::Text(_)) {
        return Err(anyhow!("API key URN '{urn}' must store SecretValue::Text"));
    }
    Ok(())
}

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

/// Thread-safe facade over the OS credential store + in-memory cache for private secrets.
pub struct KeyStore {
    store: Option<Arc<CredentialStore>>,
    require_user_presence: bool,
    cache: RwLock<HashMap<String, SecretValue>>,
    backend_error: Option<String>,
}

impl KeyStore {
    /// Returns the process-wide native OS credential store for the current platform, initializing
    /// it and loading any previously saved secrets into memory on first use.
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
                    cache: RwLock::new(HashMap::new()),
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
            cache: RwLock::new(HashMap::new()),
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
                warn!(error = %err, "failed to read saved secrets from OS credential store");
                (HashMap::new(), Some(err.to_string()))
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

    /// Saves or replaces a secret under `urn` in the OS keyring.
    pub fn set_secret(&self, urn: &str, value: SecretValue) -> Result<()> {
        validate_entry(urn, &value)?;
        if value.is_empty() {
            return self.remove_secret(urn);
        }
        let store = self.require_store()?;

        let mut next = self.snapshot();
        next.insert(urn.to_string(), value);
        persist_map_to_store(store, self.require_user_presence, &next)?;
        *self.cache.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    /// Removes a previously saved secret under `urn` from the OS keyring.
    pub fn remove_secret(&self, urn: &str) -> Result<()> {
        let store = self.require_store()?;

        let mut next = self.snapshot();
        next.remove(urn);
        persist_map_to_store(store, self.require_user_presence, &next)?;
        *self.cache.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    /// Returns the keyring-stored secret for `urn`, if any.
    pub fn get_secret(&self, urn: &str) -> Option<SecretValue> {
        self.cache
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(urn)
            .cloned()
    }

    /// Saves or replaces an API key for `env_name` (e.g. `"ANTHROPIC_API_KEY"`) in the OS keyring.
    pub fn set_key(&self, env_name: &str, raw_value: &str) -> Result<()> {
        let value = raw_value.trim();
        let urn = api_key_urn(env_name);
        if value.is_empty() {
            return self.remove_secret(&urn);
        }
        self.set_secret(&urn, SecretValue::Text(value.to_string()))
    }

    /// Removes a previously saved API key for `env_name` from the OS keyring.
    pub fn remove_key(&self, env_name: &str) -> Result<()> {
        self.remove_secret(&api_key_urn(env_name))
    }

    /// Returns the keyring-stored key for `env_name`, if any.
    pub fn get_keyring_key(&self, env_name: &str) -> Option<String> {
        self.get_secret(&api_key_urn(env_name))
            .and_then(|value| value.as_text().map(str::to_owned))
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

    fn require_store(&self) -> Result<&Arc<CredentialStore>> {
        self.store.as_ref().ok_or_else(|| {
            anyhow!(
                "{}",
                self.backend_error
                    .as_deref()
                    .unwrap_or("OS credential store is unavailable")
            )
        })
    }

    fn snapshot(&self) -> HashMap<String, SecretValue> {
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

fn open_entry(
    store: &Arc<CredentialStore>,
    require_user_presence: bool,
    user: &str,
) -> Result<Entry> {
    if require_user_presence {
        let modifiers = HashMap::from([("access-policy", "require-user-presence")]);
        Entry::new_in_store_with_modifiers(store, KEYRING_SERVICE, user, &modifiers)
            .context("failed to open OS keyring entry with userPresence access policy")
    } else {
        Entry::new_in_store(store, KEYRING_SERVICE, user).context("failed to open OS keyring entry")
    }
}

fn load_map_from_store(
    store: &Arc<CredentialStore>,
    require_user_presence: bool,
) -> Result<HashMap<String, SecretValue>> {
    let entry = open_entry(store, require_user_presence, KEYRING_USER)?;
    match entry.get_secret() {
        Ok(mut raw) => {
            if raw.is_empty() {
                return Ok(HashMap::new());
            }
            let parsed_res = postcard::from_bytes::<HashMap<String, SecretValue>>(&raw)
                .context("failed to decode saved keystore postcard data from OS keyring");
            raw.zeroize();
            let parsed = parsed_res?;
            for (urn, value) in &parsed {
                validate_entry(urn, value)?;
            }
            Ok(parsed.into_iter().filter(|(_, v)| !v.is_empty()).collect())
        }
        Err(KeyringError::NoEntry) => migrate_legacy_json_entry(store, require_user_presence),
        Err(err) => Err(anyhow!("failed to read OS keyring entry: {err}")),
    }
}

/// Temporary (Stage 1 bridge): reads the legacy JSON map from `ai_provider_api_keys`, converts
/// each entry to `urn:polyglot:ai:api-key:<ENV_NAME>` -> `SecretValue::Text`, persists the new
/// `postcard` payload under `user = "keystore"` and deletes the legacy entry.
fn migrate_legacy_json_entry(
    store: &Arc<CredentialStore>,
    require_user_presence: bool,
) -> Result<HashMap<String, SecretValue>> {
    let legacy_entry = open_entry(store, require_user_presence, LEGACY_KEYRING_USER)?;
    let mut raw = match legacy_entry.get_password() {
        Ok(raw) => raw,
        Err(KeyringError::NoEntry) => return Ok(HashMap::new()),
        Err(err) => return Err(anyhow!("failed to read legacy OS keyring entry: {err}")),
    };

    let parsed_res = if raw.trim().is_empty() {
        Ok(BTreeMap::new())
    } else {
        serde_json::from_str::<BTreeMap<String, String>>(&raw)
            .context("failed to parse legacy API keys JSON from OS keyring")
    };
    raw.zeroize();
    let parsed = parsed_res?;

    let converted: HashMap<String, SecretValue> = parsed
        .into_iter()
        .filter_map(|(env_name, value)| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some((
                    api_key_urn(&env_name),
                    SecretValue::Text(trimmed.to_string()),
                ))
            }
        })
        .collect();

    if !converted.is_empty() {
        persist_map_to_store(store, require_user_presence, &converted)?;
    }

    match legacy_entry.delete_credential() {
        Ok(()) | Err(KeyringError::NoEntry) => {}
        Err(err) => {
            warn!(error = %err, "migrated keystore to postcard, but failed to delete legacy JSON entry");
        }
    }

    info!(
        count = converted.len(),
        "migrated legacy JSON keystore entry to postcard format"
    );
    Ok(converted)
}

fn persist_map_to_store(
    store: &Arc<CredentialStore>,
    require_user_presence: bool,
    map: &HashMap<String, SecretValue>,
) -> Result<()> {
    let entry = open_entry(store, require_user_presence, KEYRING_USER)?;
    if map.is_empty() {
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(err) => Err(anyhow!("failed to delete OS keyring entry: {err}")),
        }
    } else {
        let mut serialized =
            postcard::to_stdvec(map).context("failed to serialize keystore map with postcard")?;
        let write_result = entry
            .set_secret(&serialized)
            .map_err(|err| anyhow!("failed to write OS keyring entry: {err}"));
        serialized.zeroize();
        write_result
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
        ks.set_secret(
            "urn:polyglot:sync:signing-key",
            SecretValue::Bytes(vec![0xde, 0xad, 0xbe, 0xef]),
        )
        .unwrap();
        assert_eq!(
            ks.resolve_key("OPENAI_API_KEY", env_with_openai),
            Some(("kr-openai-key".to_string(), KeySource::Keyring))
        );
        assert_eq!(
            ks.get_keyring_key_for_adapter(AdapterKind::Anthropic),
            Some("kr-anthropic-key".to_string())
        );

        // Verify the underlying keyring entry is valid postcard under user = "keystore".
        let raw_entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
        let raw_bytes = raw_entry.get_secret().unwrap();
        let decoded: HashMap<String, SecretValue> = postcard::from_bytes(&raw_bytes).unwrap();
        assert_eq!(
            decoded.get("urn:polyglot:ai:api-key:OPENAI_API_KEY"),
            Some(&SecretValue::Text("kr-openai-key".to_string()))
        );
        assert_eq!(
            decoded.get("urn:polyglot:sync:signing-key"),
            Some(&SecretValue::Bytes(vec![0xde, 0xad, 0xbe, 0xef]))
        );

        // Re-opening from the same backing store reloads persisted secrets.
        let reloaded = KeyStore::from_store(mock_store.clone());
        assert_eq!(
            reloaded.get_keyring_key("OPENAI_API_KEY").as_deref(),
            Some("kr-openai-key")
        );
        assert_eq!(
            reloaded.get_keyring_key("ANTHROPIC_API_KEY").as_deref(),
            Some("kr-anthropic-key")
        );
        assert_eq!(
            reloaded.get_secret("urn:polyglot:sync:signing-key"),
            Some(SecretValue::Bytes(vec![0xde, 0xad, 0xbe, 0xef]))
        );

        // Removing OPENAI falls back to env; removing all entries deletes the keyring entry.
        reloaded.remove_key("OPENAI_API_KEY").unwrap();
        assert_eq!(
            reloaded.resolve_key("OPENAI_API_KEY", env_with_openai),
            Some(("env-openai-key".to_string(), KeySource::Env))
        );
        reloaded.remove_key("ANTHROPIC_API_KEY").unwrap();
        reloaded
            .remove_secret("urn:polyglot:sync:signing-key")
            .unwrap();
        let entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
        assert!(matches!(entry.get_secret(), Err(KeyringError::NoEntry)));
    }

    #[test]
    fn api_key_urn_rejects_non_text_secret() {
        let mock_store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let ks = KeyStore::from_store(mock_store.clone());

        let err = ks
            .set_secret(
                &api_key_urn("OPENAI_API_KEY"),
                SecretValue::Bytes(vec![1, 2, 3]),
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("SecretValue::Text"),
            "unexpected error: {err}"
        );
        assert!(ks.get_keyring_key("OPENAI_API_KEY").is_none());

        // Corrupted payload with Bytes under an API key URN must fail on load.
        let invalid_map = HashMap::from([(
            api_key_urn("OPENAI_API_KEY"),
            SecretValue::Bytes(vec![9, 9, 9]),
        )]);
        let bytes = postcard::to_stdvec(&invalid_map).unwrap();
        let entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
        entry.set_secret(&bytes).unwrap();

        let reloaded = KeyStore::from_store(mock_store);
        assert!(reloaded.backend_error().is_some());
        assert!(reloaded.get_keyring_key("OPENAI_API_KEY").is_none());
    }

    #[test]
    fn migrates_legacy_json_entry_to_postcard_urn_map() {
        let mock_store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let legacy_entry =
            Entry::new_in_store(&mock_store, KEYRING_SERVICE, LEGACY_KEYRING_USER).unwrap();
        legacy_entry
            .set_password(
                r#"{"OPENAI_API_KEY":"  sk-openai-legacy  ","ANTHROPIC_API_KEY":"sk-ant-legacy","EMPTY_KEY":"   "}"#,
            )
            .unwrap();

        let ks = KeyStore::from_store(mock_store.clone());
        assert!(ks.backend_error().is_none());
        assert_eq!(
            ks.get_keyring_key("OPENAI_API_KEY").as_deref(),
            Some("sk-openai-legacy")
        );
        assert_eq!(
            ks.get_keyring_key("ANTHROPIC_API_KEY").as_deref(),
            Some("sk-ant-legacy")
        );
        assert_eq!(ks.get_keyring_key("EMPTY_KEY"), None);

        // New postcard entry exists under user = "keystore".
        let new_entry = Entry::new_in_store(&mock_store, KEYRING_SERVICE, KEYRING_USER).unwrap();
        let bytes = new_entry.get_secret().unwrap();
        let decoded: HashMap<String, SecretValue> = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(
            decoded.get("urn:polyglot:ai:api-key:OPENAI_API_KEY"),
            Some(&SecretValue::Text("sk-openai-legacy".to_string()))
        );
        assert_eq!(
            decoded.get("urn:polyglot:ai:api-key:ANTHROPIC_API_KEY"),
            Some(&SecretValue::Text("sk-ant-legacy".to_string()))
        );

        // Legacy entry has been deleted.
        assert!(matches!(
            legacy_entry.get_password(),
            Err(KeyringError::NoEntry)
        ));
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

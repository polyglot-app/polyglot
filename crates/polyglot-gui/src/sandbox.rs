//! Download and extraction helpers for Polyglot's built-in sandbox workspaces.

use crate::i18n::keys;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;

/// Fallback approximate size shown on the launch screen before the remote `HEAD` probe completes.
pub const FALLBACK_SANDBOX_SIZE_BYTES: u64 = 130_000;

/// Definition of a downloadable built-in sandbox workspace shown on the launch screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SandboxSpec {
    /// Stable slug used as the subfolder name under `<DATA_DIR>/sandbox/<id>` and in accessibility IDs.
    pub id: &'static str,
    /// Localization key for the sandbox display title.
    pub title_key: &'static str,
    /// Localization key for the muted description shown below the title.
    pub description_key: &'static str,
    /// Archive filename prefix before `-<version>.zip` (e.g. `"polyglot-sandbox"`).
    pub archive_prefix: &'static str,
    /// Fallback approximate download size in bytes before a `HEAD` probe completes.
    pub fallback_size_bytes: u64,
}

/// Built-in sandbox workspaces available from the launch screen.
pub const SANDBOXES: &[SandboxSpec] = &[SandboxSpec {
    id: "polyglot-app",
    title_key: keys::SANDBOX_POLYGLOT_APP_TITLE,
    description_key: keys::SANDBOX_POLYGLOT_APP_DESC,
    archive_prefix: "polyglot-sandbox",
    fallback_size_bytes: FALLBACK_SANDBOX_SIZE_BYTES,
}];

/// Returns the default built-in sandbox specification (`polyglot-app`).
pub fn default_sandbox() -> &'static SandboxSpec {
    &SANDBOXES[0]
}

/// Live progress state for downloading and extracting the sandbox workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SandboxProgress {
    /// No sandbox download or extraction is currently running.
    #[default]
    Idle,
    /// Streaming the sandbox `.zip` archive from the release mirror.
    Downloading {
        /// Bytes received so far.
        downloaded: u64,
        /// Total archive size in bytes from `Content-Length`, if known.
        total: Option<u64>,
    },
    /// Extracting entries from the downloaded `.zip` archive.
    Extracting {
        /// Number of archive entries extracted so far.
        current: usize,
        /// Total number of archive entries.
        total: usize,
    },
}

impl SandboxProgress {
    /// Returns `true` when a download or extraction is actively in progress.
    pub fn is_busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// Returns a normalized progress fraction in `0.0..=1.0` (`0..70%` download, `70..100%` extract).
    pub fn fraction(&self) -> f32 {
        match *self {
            Self::Idle => 0.0,
            Self::Downloading { downloaded, total } => match total {
                Some(t) if t > 0 => ((downloaded as f32 / t as f32).clamp(0.0, 1.0)) * 0.70,
                _ => 0.25,
            },
            Self::Extracting { current, total } => {
                let ratio = if total > 0 {
                    (current as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                0.70 + ratio * 0.30
            }
        }
    }
}

/// Resolves the root sandbox directory path (`<DATA_DIR>/sandbox`).
pub fn sandbox_dir() -> Result<PathBuf> {
    let data_dir = polyglot_lib::storage::resolve_storage_dir()
        .context("failed to resolve Polyglot data directory")?;
    Ok(data_dir.join("sandbox"))
}

/// Resolves the install directory for a specific sandbox project (`<DATA_DIR>/sandbox/<id>`).
pub fn sandbox_project_dir(id: &str) -> Result<PathBuf> {
    Ok(sandbox_dir()?.join(id))
}

/// Returns `true` if the sandbox project with slug `id` has already been extracted into
/// `<DATA_DIR>/sandbox/<id>`.
pub fn sandbox_project_exists(id: &str) -> bool {
    sandbox_project_dir(id).is_ok_and(|dir| dir.join("polyglot.toml").is_file())
}

/// Returns `true` if the default sandbox workspace has already been extracted.
pub fn sandbox_exists() -> bool {
    sandbox_project_exists(default_sandbox().id)
}

/// Returns `true` when `path` equals or lies inside `<DATA_DIR>/sandbox`.
pub fn is_in_sandbox(path: &Path) -> bool {
    let Ok(sb_dir) = sandbox_dir() else {
        return false;
    };
    let sb_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(&sb_dir));
    let target_canon = PathBuf::from(polyglot_lib::storage::canonicalize_project_root(path));
    target_canon.starts_with(&sb_canon)
}

/// Returns the Cloudflare R2 URL for the given versioned sandbox archive (`sandbox/` folder).
pub fn sandbox_download_urls_for(spec: &SandboxSpec, version: &str) -> [String; 1] {
    let clean = version.trim().trim_start_matches('v');
    let filename = format!("{}-{clean}.zip", spec.archive_prefix);
    [format!(
        "https://downloads.polyglotstudio.app/sandbox/{filename}"
    )]
}

/// Returns the Cloudflare R2 URL for the default versioned sandbox archive (`sandbox/` folder).
pub fn sandbox_download_urls(version: &str) -> [String; 1] {
    sandbox_download_urls_for(default_sandbox(), version)
}

/// Formats a byte count into a human-friendly size label (e.g. `127 KB`, `1.4 MB`).
pub fn format_download_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if (bytes as f64) >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        let kb = ((bytes as f64) / KB).round().max(1.0) as u64;
        format!("{kb} KB")
    }
}

fn build_http_client(timeout: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(format!("polyglot-gui/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .build()
        .context("failed to initialize HTTP client")
}

/// Issues a lightweight `HEAD` request to determine the exact download size in bytes for `spec`.
pub async fn probe_sandbox_size_for(spec: &SandboxSpec, version: &str) -> Option<u64> {
    let client = build_http_client(Duration::from_secs(6)).ok()?;
    for url in sandbox_download_urls_for(spec, version) {
        let Ok(resp) = client.head(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        if let Some(len) = resp.content_length().filter(|&n| n > 0) {
            return Some(len);
        }
    }
    None
}

/// Issues a lightweight `HEAD` request to determine the exact download size in bytes for the
/// default sandbox.
pub async fn probe_sandbox_size(version: &str) -> Option<u64> {
    probe_sandbox_size_for(default_sandbox(), version).await
}

async fn download_from_url(
    client: &reqwest::Client,
    url: &str,
    tx: &mpsc::UnboundedSender<SandboxProgress>,
) -> Result<Vec<u8>> {
    let mut response = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("failed to request {url}"))?;
    if !response.status().is_success() {
        bail!("HTTP {} from {url}", response.status());
    }

    let total = response.content_length();
    let mut downloaded: u64 = 0;
    let mut buf = Vec::with_capacity(total.unwrap_or(131_072) as usize);
    let _ = tx.send(SandboxProgress::Downloading { downloaded, total });

    while let Some(chunk) = response
        .chunk()
        .await
        .with_context(|| format!("failed while streaming {url}"))?
    {
        buf.extend_from_slice(&chunk);
        downloaded = buf.len() as u64;
        let _ = tx.send(SandboxProgress::Downloading { downloaded, total });
    }
    Ok(buf)
}

/// Extracts `bytes` (a `.zip` archive) into `dest_dir` via [`polyglot_lib::import_archive_from_bytes`],
/// rejecting path-traversal entries (`../`), validating `polyglot.toml` and reporting per-entry progress.
pub fn extract_zip_bytes(
    bytes: &[u8],
    dest_dir: &Path,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<()> {
    polyglot_lib::import_archive_from_bytes(bytes, dest_dir, true, |progress| {
        on_progress(progress.current, progress.total);
    })
    .map(|_| ())
    .map_err(|err| anyhow::anyhow!("{err}"))
}

/// Downloads `<archive_prefix>-<version>.zip` for `spec` and extracts it into `dest_dir`,
/// sending progress updates over `tx`.
pub async fn download_and_extract_sandbox_for(
    spec: &SandboxSpec,
    version: &str,
    dest_dir: PathBuf,
    tx: mpsc::UnboundedSender<SandboxProgress>,
) -> Result<PathBuf> {
    let client = build_http_client(Duration::from_secs(60))?;
    let urls = sandbox_download_urls_for(spec, version);
    let mut last_err = None;
    let mut archive_bytes = None;

    for url in &urls {
        match download_from_url(&client, url, &tx).await {
            Ok(bytes) => {
                archive_bytes = Some(bytes);
                break;
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    let bytes = match archive_bytes {
        Some(bytes) => bytes,
        None => {
            return Err(
                last_err.unwrap_or_else(|| anyhow::anyhow!("failed to download sandbox archive"))
            );
        }
    };

    let dest_clone = dest_dir.clone();
    let tx_extract = tx.clone();
    tokio::task::spawn_blocking(move || {
        extract_zip_bytes(&bytes, &dest_clone, |current, total| {
            let _ = tx_extract.send(SandboxProgress::Extracting { current, total });
        })
    })
    .await
    .context("sandbox extraction task panicked")??;

    Ok(dest_dir)
}

/// Downloads the default sandbox archive and extracts it into `dest_dir`, sending progress updates
/// over `tx`.
pub async fn download_and_extract_sandbox(
    version: &str,
    dest_dir: PathBuf,
    tx: mpsc::UnboundedSender<SandboxProgress>,
) -> Result<PathBuf> {
    download_and_extract_sandbox_for(default_sandbox(), version, dest_dir, tx).await
}

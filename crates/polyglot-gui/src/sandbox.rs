//! Download and extraction helpers for Polyglot's built-in sandbox workspace.

use anyhow::{Context as _, Result, bail};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;

/// Fallback approximate size shown on the launch screen before the remote `HEAD` probe completes.
pub const FALLBACK_SANDBOX_SIZE_BYTES: u64 = 130_000;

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

/// Resolves the sandbox directory path (`<DATA_DIR>/sandbox`).
pub fn sandbox_dir() -> Result<PathBuf> {
    let data_dir = polyglot_lib::storage::resolve_storage_dir()
        .context("failed to resolve Polyglot data directory")?;
    Ok(data_dir.join("sandbox"))
}

/// Returns `true` if a sandbox workspace has already been extracted into `<DATA_DIR>/sandbox`.
pub fn sandbox_exists() -> bool {
    sandbox_dir().is_ok_and(|dir| dir.join("polyglot.toml").is_file())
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

/// Returns the primary (Cloudflare R2) and fallback (GitHub Releases) URLs for the sandbox archive.
pub fn sandbox_download_urls(version: &str) -> [String; 2] {
    let clean = version.trim().trim_start_matches('v');
    let filename = format!("polyglot-sandbox-{clean}.zip");
    [
        format!("https://downloads.polyglotstudio.app/v{clean}/{filename}"),
        format!("https://github.com/polyglot-app/polyglot/releases/download/v{clean}/{filename}"),
    ]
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

/// Issues a lightweight `HEAD` request to determine the exact download size in bytes.
pub async fn probe_sandbox_size(version: &str) -> Option<u64> {
    let client = build_http_client(Duration::from_secs(6)).ok()?;
    for url in sandbox_download_urls(version) {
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

/// Extracts `bytes` (a `.zip` archive) into `dest_dir` via a temporary staging folder,
/// rejecting path-traversal entries (`../`) and reporting per-entry progress.
pub fn extract_zip_bytes(
    bytes: &[u8],
    dest_dir: &Path,
    on_progress: impl Fn(usize, usize),
) -> Result<()> {
    let parent = dest_dir
        .parent()
        .context("sandbox destination has no parent directory")?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;

    let staging_dir = parent.join(format!(".sandbox-staging-{}", std::process::id()));
    if staging_dir.exists() {
        std::fs::remove_dir_all(&staging_dir)
            .with_context(|| format!("failed to clean {}", staging_dir.display()))?;
    }
    std::fs::create_dir_all(&staging_dir)
        .with_context(|| format!("failed to create {}", staging_dir.display()))?;

    let result = extract_into_staging(bytes, &staging_dir, &on_progress);
    if let Err(err) = result {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    if dest_dir.exists() {
        std::fs::remove_dir_all(dest_dir)
            .with_context(|| format!("failed to replace {}", dest_dir.display()))?;
    }
    std::fs::rename(&staging_dir, dest_dir).with_context(|| {
        format!(
            "failed to move {} to {}",
            staging_dir.display(),
            dest_dir.display()
        )
    })?;
    Ok(())
}

fn extract_into_staging(
    bytes: &[u8],
    staging_dir: &Path,
    on_progress: &impl Fn(usize, usize),
) -> Result<()> {
    let reader = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader).context("invalid sandbox zip archive")?;
    let total = archive.len();
    on_progress(0, total);

    for idx in 0..total {
        let mut entry = archive
            .by_index(idx)
            .with_context(|| format!("failed to read zip entry {idx}"))?;
        let Some(rel_path) = entry.enclosed_name() else {
            bail!("sandbox archive contains unsafe path: {:?}", entry.name());
        };
        let out_path = staging_dir.join(rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)
                .with_context(|| format!("failed to create {}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create {}", parent.display()))?;
            }
            let mut out_file = std::fs::File::create(&out_path)
                .with_context(|| format!("failed to create {}", out_path.display()))?;
            std::io::copy(&mut entry, &mut out_file)
                .with_context(|| format!("failed to write {}", out_path.display()))?;
        }
        on_progress(idx + 1, total);
    }
    Ok(())
}

/// Downloads `polyglot-sandbox-<version>.zip` (trying Cloudflare R2 first, then GitHub Releases)
/// and extracts it into `dest_dir`, sending progress updates over `tx`.
pub async fn download_and_extract_sandbox(
    version: &str,
    dest_dir: PathBuf,
    tx: mpsc::UnboundedSender<SandboxProgress>,
) -> Result<PathBuf> {
    let client = build_http_client(Duration::from_secs(60))?;
    let urls = sandbox_download_urls(version);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn download_urls_use_r2_primary_and_github_fallback() {
        let urls = sandbox_download_urls("v0.4.0");
        assert_eq!(
            urls[0],
            "https://downloads.polyglotstudio.app/v0.4.0/polyglot-sandbox-0.4.0.zip"
        );
        assert_eq!(
            urls[1],
            "https://github.com/polyglot-app/polyglot/releases/download/v0.4.0/polyglot-sandbox-0.4.0.zip"
        );
    }

    #[test]
    fn format_download_size_formats_kb_and_mb() {
        assert_eq!(format_download_size(512), "1 KB");
        assert_eq!(format_download_size(130_000), "127 KB");
        assert_eq!(format_download_size(1_572_864), "1.5 MB");
    }

    #[test]
    fn extract_zip_bytes_extracts_files_and_reports_progress() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("polyglot.toml", options).unwrap();
            writer
                .write_all(b"version = 1\n[workspace]\nname = \"Test\"\nmembers = []\n")
                .unwrap();
            writer.start_file("locales/en/main.mf2", options).unwrap();
            writer.write_all(b"hello = Hello\n").unwrap();
            writer.finish().unwrap();
        }
        let zip_bytes = cursor.into_inner();
        let tmp_root = std::env::temp_dir().join(format!(
            "polyglot-sandbox-extract-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_root);
        let dest = tmp_root.join("sandbox");
        let events = std::cell::RefCell::new(Vec::new());

        extract_zip_bytes(&zip_bytes, &dest, |cur, tot| {
            events.borrow_mut().push((cur, tot));
        })
        .unwrap();

        assert!(dest.join("polyglot.toml").is_file());
        assert_eq!(
            std::fs::read_to_string(dest.join("locales/en/main.mf2")).unwrap(),
            "hello = Hello\n"
        );
        assert_eq!(*events.borrow(), vec![(0, 2), (1, 2), (2, 2)]);
        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn extract_zip_bytes_rejects_zip_slip_paths() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("../escape.txt", options).unwrap();
            writer.write_all(b"nope").unwrap();
            writer.finish().unwrap();
        }
        let zip_bytes = cursor.into_inner();
        let tmp_root = std::env::temp_dir().join(format!(
            "polyglot-sandbox-zipslip-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_root);
        let dest = tmp_root.join("sandbox");

        let err = extract_zip_bytes(&zip_bytes, &dest, |_, _| {}).unwrap_err();
        assert!(err.to_string().contains("unsafe path"));
        assert!(!tmp_root.join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(&tmp_root);
    }
}

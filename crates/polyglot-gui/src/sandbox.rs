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
    /// Published `.zip` archive filename inside the R2 `sandbox/` folder.
    pub archive_filename: &'static str,
    /// Fallback approximate download size in bytes before a `HEAD` probe completes.
    pub fallback_size_bytes: u64,
}

/// Built-in sandbox workspaces available from the launch screen in display order.
pub const SANDBOXES: &[SandboxSpec] = &[
    SandboxSpec {
        id: "todo",
        title_key: keys::SANDBOX_TODO_TITLE,
        description_key: keys::SANDBOX_TODO_DESC,
        archive_filename: "todo-sandbox.zip",
        fallback_size_bytes: FALLBACK_SANDBOX_SIZE_BYTES,
    },
    SandboxSpec {
        id: "polyglot-app",
        title_key: keys::SANDBOX_POLYGLOT_APP_TITLE,
        description_key: keys::SANDBOX_POLYGLOT_APP_DESC,
        archive_filename: "polyglot-sandbox.zip",
        fallback_size_bytes: FALLBACK_SANDBOX_SIZE_BYTES,
    },
];

/// Returns the default built-in sandbox specification (`todo`).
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

/// Returns the Cloudflare R2 URL for the given sandbox archive (`sandbox/` folder).
pub fn sandbox_download_urls_for(spec: &SandboxSpec) -> [String; 1] {
    [format!(
        "https://downloads.polyglotstudio.app/sandbox/{}",
        spec.archive_filename
    )]
}

/// Returns the Cloudflare R2 URL for the `.sha256` checksum file matching `spec`.
pub fn sandbox_sha256_url_for(spec: &SandboxSpec) -> String {
    format!(
        "https://downloads.polyglotstudio.app/sandbox/{}.sha256",
        spec.archive_filename
    )
}

/// Returns the Cloudflare R2 URL for the default sandbox archive (`sandbox/` folder).
pub fn sandbox_download_urls() -> [String; 1] {
    sandbox_download_urls_for(default_sandbox())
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

/// Appends a timestamp-based `r=<nanos>` query parameter to bypass CDN/edge caching.
pub fn cache_busted_url(url: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}r={nanos}")
}

/// Issues a lightweight `HEAD` request to determine the exact download size in bytes for `spec`.
pub async fn probe_sandbox_size_for(spec: &SandboxSpec) -> Option<u64> {
    let client = build_http_client(Duration::from_secs(6)).ok()?;
    for url in sandbox_download_urls_for(spec) {
        let req_url = cache_busted_url(&url);
        let Ok(resp) = client.head(&req_url).send().await else {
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
pub async fn probe_sandbox_size() -> Option<u64> {
    probe_sandbox_size_for(default_sandbox()).await
}

async fn download_from_url(
    client: &reqwest::Client,
    url: &str,
    tx: &mpsc::UnboundedSender<SandboxProgress>,
) -> Result<Vec<u8>> {
    let req_url = cache_busted_url(url);
    let mut response = client
        .get(&req_url)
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

async fn download_text_from_url(client: &reqwest::Client, url: &str) -> Result<String> {
    let req_url = cache_busted_url(url);
    let response = client
        .get(&req_url)
        .send()
        .await
        .with_context(|| format!("failed to request {url}"))?;
    if !response.status().is_success() {
        bail!("HTTP {} from {url}", response.status());
    }
    response
        .text()
        .await
        .with_context(|| format!("failed to read text from {url}"))
}

/// Computes the lowercase 64-character hexadecimal SHA-256 digest of `data` (FIPS 180-4).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        sha256_compress(&mut state, chunk, &K);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{word:08x}");
    }
    hex
}

fn sha256_compress(state: &mut [u32; 8], chunk: &[u8; 64], k: &[u32; 64]) {
    let mut w = [0u32; 64];
    for (i, bytes) in chunk.as_chunks::<4>().0.iter().enumerate() {
        w[i] = u32::from_be_bytes(*bytes);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(k[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Parses a `.sha256` checksum file (either `<hex>` or `<hex>  <filename>`) and returns the
/// normalized lowercase 64-character hexadecimal digest.
pub fn parse_sha256_checksum(raw: &str) -> Result<String> {
    let token = raw
        .split_whitespace()
        .next()
        .ok_or_else(|| anyhow::anyhow!("SHA-256 checksum file is empty"))?;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid SHA-256 checksum format");
    }
    Ok(token.to_ascii_lowercase())
}

/// Verifies that `data` matches the SHA-256 digest in `expected_checksum_text`.
pub fn verify_sha256(data: &[u8], expected_checksum_text: &str) -> Result<()> {
    let expected = parse_sha256_checksum(expected_checksum_text)?;
    let actual = sha256_hex(data);
    if actual != expected {
        bail!("SHA-256 checksum mismatch (expected {expected}, got {actual})");
    }
    Ok(())
}

/// Downloads `spec.archive_filename`, verifies its SHA-256 checksum against the companion
/// `.sha256` file and extracts it into `dest_dir`, sending progress updates over `tx`.
pub async fn download_and_extract_sandbox_for(
    spec: &SandboxSpec,
    dest_dir: PathBuf,
    tx: mpsc::UnboundedSender<SandboxProgress>,
) -> Result<PathBuf> {
    let client = build_http_client(Duration::from_secs(60))?;
    let urls = sandbox_download_urls_for(spec);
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

    let sha_url = sandbox_sha256_url_for(spec);
    let expected_sha = download_text_from_url(&client, &sha_url)
        .await
        .with_context(|| {
            format!(
                "failed to download SHA-256 checksum for {}",
                spec.archive_filename
            )
        })?;
    verify_sha256(&bytes, &expected_sha)
        .with_context(|| format!("SHA-256 verification failed for {}", spec.archive_filename))?;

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

/// Downloads the default sandbox archive, verifies its SHA-256 checksum and extracts it into
/// `dest_dir`, sending progress updates over `tx`.
pub async fn download_and_extract_sandbox(
    dest_dir: PathBuf,
    tx: mpsc::UnboundedSender<SandboxProgress>,
) -> Result<PathBuf> {
    download_and_extract_sandbox_for(default_sandbox(), dest_dir, tx).await
}

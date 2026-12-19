//! Crash-safe cross-process OS kernel build locking inspired by Cargo's `FileLock`.
//!
//! Each project is assigned a deterministic lock file inside the user's OS cache directory
//! (keeping project git repositories clean). Locks use Rust's standard library
//! `std::fs::File::lock` / `try_lock` / `unlock` (`flock(2)` on Unix, `LockFileEx` on Windows).
//!
//! Because kernel locks are bound to the open file descriptor, the OS automatically releases
//! the lock if a process exits, panics or is forcefully terminated (`SIGKILL`), preventing stale
//! lock deadlocks. Lock files are intentionally never unlinked on drop to avoid Unix inode races.

use crate::error::PolyglotError;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Optional environment variable overriding the directory where Polyglot stores lock files.
pub const LOCK_DIR_ENV: &str = "POLYGLOT_LOCK_DIR";

/// Exclusive cross-process OS kernel lock guarding compilation and output writes for a single
/// Polyglot project.
///
/// The lock is released automatically when this guard is dropped or when the owning process
/// terminates.
#[derive(Debug)]
pub struct ProjectBuildLock {
    file: File,
    lock_path: PathBuf,
}

impl ProjectBuildLock {
    /// Acquires an exclusive build lock for `project_root`.
    ///
    /// Attempts a non-blocking `try_lock` first. If another process currently holds the lock,
    /// `on_waiting` is invoked once with the lock file path before blocking until the lock
    /// becomes available.
    pub fn acquire(
        project_root: &Path,
        on_waiting: impl FnOnce(&Path),
    ) -> Result<Self, PolyglotError> {
        let lock_dir = default_lock_dir();
        Self::acquire_in(&lock_dir, project_root, on_waiting)
    }

    /// Non-blocking attempt to acquire an exclusive build lock for `project_root`.
    ///
    /// Returns `Ok(Some(lock))` if acquired immediately, or `Ok(None)` if another process
    /// currently holds the lock.
    pub fn try_acquire(project_root: &Path) -> Result<Option<Self>, PolyglotError> {
        let lock_dir = default_lock_dir();
        Self::try_acquire_in(&lock_dir, project_root)
    }

    /// Asynchronously acquires an exclusive build lock for `project_root` using
    /// `tokio::task::spawn_blocking` so blocking kernel waits never stall async worker or UI
    /// threads.
    pub async fn acquire_async<F>(
        project_root: PathBuf,
        on_waiting: F,
    ) -> Result<Self, PolyglotError>
    where
        F: FnOnce(&Path) + Send + 'static,
    {
        let fallback_path = project_root.clone();
        tokio::task::spawn_blocking(move || Self::acquire(&project_root, on_waiting))
            .await
            .map_err(|err| PolyglotError::Io {
                path: fallback_path,
                source: std::io::Error::other(format!("build lock task failed: {err}")),
            })?
    }

    /// Returns the path of the underlying lock file in the OS cache directory.
    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    /// Acquires an exclusive build lock for `project_root` inside an explicit `lock_dir`.
    pub fn acquire_in(
        lock_dir: &Path,
        project_root: &Path,
        on_waiting: impl FnOnce(&Path),
    ) -> Result<Self, PolyglotError> {
        let (mut file, lock_path, canonical_root) = open_lock_file(lock_dir, project_root)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                on_waiting(&lock_path);
                file.lock().map_err(|source| PolyglotError::Io {
                    path: lock_path.clone(),
                    source,
                })?;
            }
            Err(TryLockError::Error(source)) => {
                return Err(PolyglotError::Io {
                    path: lock_path,
                    source,
                });
            }
        }
        write_lock_metadata(&mut file, &canonical_root);
        Ok(Self { file, lock_path })
    }

    /// Non-blocking attempt to acquire an exclusive build lock for `project_root` inside an
    /// explicit `lock_dir`.
    pub fn try_acquire_in(
        lock_dir: &Path,
        project_root: &Path,
    ) -> Result<Option<Self>, PolyglotError> {
        let (mut file, lock_path, canonical_root) = open_lock_file(lock_dir, project_root)?;
        match file.try_lock() {
            Ok(()) => {
                write_lock_metadata(&mut file, &canonical_root);
                Ok(Some(Self { file, lock_path }))
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(PolyglotError::Io {
                path: lock_path,
                source,
            }),
        }
    }
}

impl Drop for ProjectBuildLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Resolves the deterministic lock file path for `project_root` inside [`default_lock_dir`].
pub fn lock_file_path_for(project_root: &Path) -> PathBuf {
    let lock_dir = default_lock_dir();
    let canonical = canonical_project_root(project_root);
    lock_file_path_in(&lock_dir, &canonical)
}

/// Resolves the OS user cache directory used to store per-project build lock files.
pub fn default_lock_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os(LOCK_DIR_ENV)
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(home)
                .join("Library")
                .join("Caches")
                .join("app.polyglot")
                .join("locks");
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("polyglot").join("locks");
        }
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(home)
                .join(".cache")
                .join("polyglot")
                .join("locks");
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(local).join("polyglot").join("locks");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Local")
                .join("polyglot")
                .join("locks");
        }
    }

    std::env::temp_dir().join("polyglot-locks")
}

fn canonical_project_root(project_root: &Path) -> PathBuf {
    project_root
        .canonicalize()
        .or_else(|_| std::path::absolute(project_root))
        .unwrap_or_else(|_| project_root.to_path_buf())
}

fn open_lock_file(
    lock_dir: &Path,
    project_root: &Path,
) -> Result<(File, PathBuf, PathBuf), PolyglotError> {
    std::fs::create_dir_all(lock_dir).map_err(|source| PolyglotError::Io {
        path: lock_dir.to_path_buf(),
        source,
    })?;
    let canonical = canonical_project_root(project_root);
    let lock_path = lock_file_path_in(lock_dir, &canonical);
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|source| PolyglotError::Io {
            path: lock_path.clone(),
            source,
        })?;
    Ok((file, lock_path, canonical))
}

fn write_lock_metadata(file: &mut File, canonical_root: &Path) {
    let _ = file.set_len(0);
    let _ = file.seek(SeekFrom::Start(0));
    let _ = writeln!(
        file,
        "pid={}\nproject={}",
        std::process::id(),
        canonical_root.display()
    );
}

/// Resolves the deterministic lock file path for a canonicalized project root inside `lock_dir`.
pub fn lock_file_path_in(lock_dir: &Path, canonical_root: &Path) -> PathBuf {
    let slug = sanitize_slug(
        canonical_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project"),
    );
    let hash = hash_path_128(canonical_root);
    lock_dir.join(format!("{slug}-{hash}.lock"))
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(32));
    for ch in raw.chars() {
        if out.len() >= 32 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "project".to_string()
    } else {
        out
    }
}

/// Deterministic 128-bit dual FNV-1a hash encoded as 32 lowercase hex characters.
fn hash_path_128(path: &Path) -> String {
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for &b in bytes {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 ^= u64::from(b).wrapping_add(0x9e);
        h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h1:016x}{h2:016x}")
}

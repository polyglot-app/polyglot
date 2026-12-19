//! Integration tests: lock_tests.

use polyglot_lib::lock::{ProjectBuildLock, lock_file_path_in};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tempfile::TempDir;

#[test]
fn acquire_and_drop_releases_lock() {
    let lock_dir = TempDir::new().unwrap();
    let project_dir = TempDir::new().unwrap();

    let guard = ProjectBuildLock::try_acquire_in(lock_dir.path(), project_dir.path())
        .unwrap()
        .expect("initial lock should succeed");
    assert!(guard.lock_path().is_file());

    // Second non-blocking attempt while held must report WouldBlock (Ok(None)).
    let contended = ProjectBuildLock::try_acquire_in(lock_dir.path(), project_dir.path()).unwrap();
    assert!(contended.is_none());

    drop(guard);

    // Immediately re-acquirable after drop.
    let reacquired = ProjectBuildLock::try_acquire_in(lock_dir.path(), project_dir.path())
        .unwrap()
        .expect("lock should be free after drop");
    drop(reacquired);
}

#[test]
fn contended_acquire_invokes_wait_callback_and_unblocks_on_release() {
    let lock_dir = TempDir::new().unwrap();
    let project_dir = TempDir::new().unwrap();

    let guard = ProjectBuildLock::acquire_in(lock_dir.path(), project_dir.path(), |_| {})
        .expect("initial lock");

    let waited = Arc::new(AtomicBool::new(false));
    let waited_clone = Arc::clone(&waited);
    let lock_dir_path = lock_dir.path().to_path_buf();
    let proj_path = project_dir.path().to_path_buf();

    let handle = std::thread::spawn(move || {
        let g = ProjectBuildLock::acquire_in(&lock_dir_path, &proj_path, |_| {
            waited_clone.store(true, Ordering::SeqCst);
        })
        .expect("second lock after release");
        drop(g);
    });

    // Give the waiter thread time to hit WouldBlock and invoke on_waiting.
    for _ in 0..100 {
        if waited.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        waited.load(Ordering::SeqCst),
        "contended waiter should invoke on_waiting callback"
    );

    drop(guard);
    handle.join().expect("waiter thread should unblock cleanly");
}

async fn run_locked_task(
    lock_dir_path: PathBuf,
    proj_path: PathBuf,
    active: Arc<AtomicUsize>,
    max_concurrent: Arc<AtomicUsize>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _guard = tokio::task::spawn_blocking(move || {
        ProjectBuildLock::acquire_in(&lock_dir_path, &proj_path, |_| {})
    })
    .await??;

    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
    max_concurrent.fetch_max(now, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(15)).await;
    active.fetch_sub(1, Ordering::SeqCst);
    Ok(())
}

#[tokio::test]
async fn async_acquire_serializes_concurrent_tasks() {
    let lock_dir = TempDir::new().unwrap();
    let project_dir = TempDir::new().unwrap();

    let active = Arc::new(AtomicUsize::new(0));
    let max_concurrent = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for _ in 0..4 {
        handles.push(tokio::spawn(run_locked_task(
            lock_dir.path().to_path_buf(),
            project_dir.path().to_path_buf(),
            Arc::clone(&active),
            Arc::clone(&max_concurrent),
        )));
    }

    for h in handles {
        h.await.unwrap().unwrap();
    }
    assert_eq!(
        max_concurrent.load(Ordering::SeqCst),
        1,
        "at most one task may hold the project build lock at a time"
    );
}

#[test]
fn lock_file_path_is_deterministic_and_distinct_per_project() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let lock_dir = TempDir::new().unwrap();

    let p1 = lock_file_path_in(lock_dir.path(), &dir_a.path().canonicalize().unwrap());
    let p2 = lock_file_path_in(lock_dir.path(), &dir_a.path().canonicalize().unwrap());
    let p3 = lock_file_path_in(lock_dir.path(), &dir_b.path().canonicalize().unwrap());

    assert_eq!(p1, p2);
    assert_ne!(p1, p3);
}

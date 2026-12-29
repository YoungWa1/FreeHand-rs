use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test]
async fn early_return_cancels_and_waits_for_every_subtask_to_clean_up() {
    let mut guard = SubtaskGuard::default();
    let cleaned = Arc::new(AtomicUsize::new(0));
    for index in 0..3 {
        let token = guard.cancel.clone();
        let cleaned = Arc::clone(&cleaned);
        guard.handles.insert(
            index,
            tokio::spawn(async move {
                token.cancelled().await;
                // The work after the token fires stands for `kill_tree` and waiting for the process.
                tokio::time::sleep(Duration::from_millis(20)).await;
                cleaned.fetch_add(1, Ordering::SeqCst);
                Ok(String::new())
            }),
        );
    }
    guard.cancel_and_wait().await;
    assert!(
        guard.handles.is_empty(),
        "every handle is joined, not detached or aborted"
    );
    assert_eq!(
        cleaned.load(Ordering::SeqCst),
        3,
        "the early return happened after all cleanups finished"
    );
}

#[tokio::test]
async fn dropping_the_guard_signals_cancel_without_aborting_cleanup() {
    let mut guard = SubtaskGuard::default();
    let token = guard.cancel.clone();
    let cleaned = Arc::new(AtomicUsize::new(0));
    let task_cleaned = Arc::clone(&cleaned);
    guard.handles.insert(
        0,
        tokio::spawn(async move {
            token.cancelled().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            task_cleaned.fetch_add(1, Ordering::SeqCst);
            Ok(String::new())
        }),
    );
    drop(guard);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        cleaned.load(Ordering::SeqCst),
        1,
        "Drop only signals cancellation; the task still reaches cleanup"
    );
}

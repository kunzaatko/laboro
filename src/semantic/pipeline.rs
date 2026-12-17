//! The concurrent index pipeline: an extraction lane that runs ahead and a processing lane.
//!
//! The extraction lane keeps up to `[mineru].concurrency` MinerU tasks in flight over the targets
//! that need extraction, in plan order. Its results go to the disk cache, so it only reports each
//! completion on an unbounded channel and is never held back by the slower stages: the MinerU
//! server works through the whole queue at its own pace. The processing lane takes the cached
//! targets at once and every target as soon as its extraction succeeds, and runs at most
//! [`DOCUMENTS_IN_FLIGHT`] of them (chunk, enrich, embed, write) at a time, which bounds memory.
//!
//! Both lanes run in the caller's task, so the stage functions may borrow the run's services. The
//! remote services bound their own requests (see `Enricher` and `EmbeddingClient`). Cancellation
//! is the stage functions' business: they check the run's token and fail their target.

use std::future::Future;

use futures::channel::mpsc;
use futures::{StreamExt as _, stream};

/// Targets in the processing lane at once.
pub(crate) const DOCUMENTS_IN_FLIGHT: usize = 16;

/// Zotero lookups in flight while planning.
pub(crate) const PLANNING_CONCURRENCY: usize = 8;

/// Runs `extract` over `to_extract` with up to `concurrency` in flight, in plan order, and hands
/// every result to `done` as it completes.
pub(crate) async fn extraction_lane<T, R, X, XF>(
    to_extract: Vec<T>,
    concurrency: usize,
    extract: X,
    mut done: impl FnMut(R),
) where
    X: Fn(T) -> XF,
    XF: Future<Output = R>,
{
    stream::iter(to_extract)
        .map(extract)
        .buffer_unordered(concurrency.max(1))
        .for_each(|result| {
            done(result);
            std::future::ready(())
        })
        .await;
}

/// Runs both lanes. `cached` targets enter the processing lane at once; `to_extract` targets go
/// through `extract` first, which either passes the target on (`Ok`) or ends it with an outcome
/// (`Err`). Every target ends in exactly one outcome, handed to `done` in completion order.
pub(crate) async fn run<E, T, O, X, XF, P, PF>(
    cached: Vec<T>,
    to_extract: Vec<E>,
    concurrency: usize,
    extract: X,
    process: P,
    mut done: impl FnMut(O),
) where
    X: Fn(E) -> XF,
    XF: Future<Output = Result<T, O>>,
    P: Fn(T) -> PF,
    PF: Future<Output = O>,
{
    let (sender, receiver) = mpsc::unbounded();
    let extraction = async move {
        extraction_lane(to_extract, concurrency, extract, |result| {
            // The receiver lives as long as the processing lane, which outlives this lane.
            let _ = sender.unbounded_send(result);
        })
        .await;
    };
    let process = &process;
    let processing = stream::iter(cached.into_iter().map(Ok))
        .chain(receiver)
        .map(|entry| async move {
            match entry {
                Ok(target) => process(target).await,
                Err(outcome) => outcome,
            }
        })
        .buffer_unordered(DOCUMENTS_IN_FLIGHT)
        .for_each(|outcome| {
            done(outcome);
            std::future::ready(())
        });
    futures::join!(extraction, processing);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::*;

    #[tokio::test]
    async fn extraction_keeps_running_while_processing_is_blocked() {
        const TARGETS: usize = 12;
        let extracted = AtomicUsize::new(0);
        let all_extracted = Notify::new();
        let processed = AtomicUsize::new(0);
        let mut outcomes = Vec::new();
        let run = run(
            vec![100],
            (0..TARGETS).collect(),
            2,
            |target| {
                let (extracted, all_extracted) = (&extracted, &all_extracted);
                async move {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    if extracted.fetch_add(1, Ordering::SeqCst) + 1 == TARGETS {
                        all_extracted.notify_one();
                    }
                    Ok(target)
                }
            },
            |target| {
                let (extracted, all_extracted, processed) = (&extracted, &all_extracted, &processed);
                async move {
                    // The first target to arrive blocks processing until every extraction is done:
                    // if extraction waited on processing, this would never finish.
                    if processed.fetch_add(1, Ordering::SeqCst) == 0 {
                        all_extracted.notified().await;
                        assert_eq!(extracted.load(Ordering::SeqCst), TARGETS);
                    }
                    target
                }
            },
            |outcome| outcomes.push(outcome),
        );
        tokio::time::timeout(Duration::from_secs(10), run).await.expect("extraction ran ahead");
        outcomes.sort_unstable();
        let mut expected: Vec<usize> = (0..TARGETS).collect();
        expected.push(100);
        assert_eq!(outcomes, expected, "every target ends exactly once");
    }

    #[tokio::test]
    async fn extraction_runs_at_most_the_configured_tasks_in_plan_order() {
        let in_flight = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let started = Mutex::new(Vec::new());
        let mut results = Vec::new();
        extraction_lane(
            (0..9).collect(),
            3,
            |target: usize| {
                let (in_flight, most, started) = (&in_flight, &most, &started);
                async move {
                    started.lock().expect("lock").push(target);
                    let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    target
                }
            },
            |target| results.push(target),
        )
        .await;
        assert_eq!(most.load(Ordering::SeqCst), 3);
        assert_eq!(*started.lock().expect("lock"), (0..9).collect::<Vec<_>>(), "submitted in plan order");
        assert_eq!(results.len(), 9);
    }

    #[tokio::test]
    async fn a_failure_ends_only_its_target() {
        let mut outcomes = Vec::new();
        run(
            vec![Ok::<usize, usize>(0)],
            vec![Ok::<usize, usize>(1), Err(2), Ok(3)],
            2,
            |target: Result<usize, usize>| async move {
                match target {
                    Ok(id) => Ok(Ok(id)),
                    Err(id) => Err(format!("{id}: extraction failed")),
                }
            },
            |target| async move {
                match target {
                    Ok(3) => "3: embedding failed".to_owned(),
                    Ok(id) => format!("{id}: written"),
                    Err(id) => format!("{id}: unexpected"),
                }
            },
            |outcome| outcomes.push(outcome),
        )
        .await;
        outcomes.sort();
        assert_eq!(outcomes, ["0: written", "1: written", "2: extraction failed", "3: embedding failed"]);
    }

    #[tokio::test]
    async fn processing_runs_at_most_documents_in_flight() {
        let in_flight = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let mut count = 0;
        run(
            (0..DOCUMENTS_IN_FLIGHT * 2).collect(),
            Vec::new(),
            1,
            |target: usize| async move { Ok::<_, ()>(target) },
            |_| {
                let (in_flight, most) = (&in_flight, &most);
                async move {
                    let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                }
            },
            |()| count += 1,
        )
        .await;
        assert_eq!(count, DOCUMENTS_IN_FLIGHT * 2);
        assert_eq!(most.load(Ordering::SeqCst), DOCUMENTS_IN_FLIGHT);
    }
}

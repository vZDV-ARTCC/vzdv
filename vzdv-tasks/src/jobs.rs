//! Scheduled jobs that cannot hold the scheduler back.
//!
//! clokwerk's `run_pending()` future waits until every job that was due has
//! finished, so one slow job (the full activity true-up takes about 14
//! minutes) used to delay every other job. A job wrapped with [`guarded`]
//! is spawned onto its own tokio task instead and the scheduler moves on at
//! once. Each job also gets a timeout, and a guard so that a run still going
//! when the job is due again is not started a second time.

use log::{error, warn};
use std::{
    future::{Future, Ready},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    task::JoinHandle,
    time::{Instant, timeout_at},
};

/// The guard of every job made with [`guarded`], for [`finish`].
static GUARDS: Mutex<Vec<(&str, Arc<Semaphore>)>> = Mutex::new(Vec::new());

/// How one start of a guarded job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The job ran to its end within its timeout.
    Finished,
    /// The job ran past its timeout and was cancelled.
    TimedOut,
    /// The previous run of the job was still going, so this one did not start.
    Skipped,
}

/// Wrap a job for `scheduler.every(..).run(..)`.
///
/// Each call of the returned closure spawns one run of `job` onto its own
/// tokio task and returns a future that is already complete, so the
/// scheduler never waits for the job. A run is cancelled (and an error
/// logged) if it takes longer than `timeout`. If the previous run of the
/// same job is still going, the call logs a warning and skips this run.
///
/// Call the closure from inside the tokio runtime.
pub fn guarded<F, Fut>(
    name: &'static str,
    timeout: Duration,
    mut job: F,
) -> impl FnMut() -> Ready<()> + Send + 'static
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let guard = Arc::new(Semaphore::new(1));
    GUARDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((name, Arc::clone(&guard)));
    move || {
        // The run goes on without us; it logs its own timeout.
        drop(start(name, timeout, &guard, &mut job));
        std::future::ready(())
    }
}

/// Before the process exits: let no job start any more, and wait up to `wait`, for all of
/// them together, for the ones still running.
pub async fn finish(wait: Duration) {
    let guards = std::mem::take(&mut *GUARDS.lock().unwrap_or_else(PoisonError::into_inner));
    finish_all(&guards, wait).await;
}

/// Take the permit of every guard for good, as it comes free, until `wait` has passed.
async fn finish_all(guards: &[(&str, Arc<Semaphore>)], wait: Duration) {
    let deadline = Instant::now() + wait;
    for (name, guard) in guards {
        match timeout_at(deadline, guard.acquire()).await {
            Ok(permit) => permit.expect("a guard is never closed").forget(),
            Err(_) => warn!("job '{name}' is still running, stopping anyway"),
        }
    }
}

/// Start one run of `job` unless the previous run still holds `guard`.
///
/// The run holds the guard's only permit until it finishes or times out.
/// The returned handle resolves to how the run ended.
fn start<F, Fut>(
    name: &'static str,
    timeout: Duration,
    guard: &Arc<Semaphore>,
    job: &mut F,
) -> JoinHandle<Outcome>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let Ok(permit) = Arc::clone(guard).try_acquire_owned() else {
        warn!("job '{name}' is still running, skipping this run");
        return tokio::spawn(std::future::ready(Outcome::Skipped));
    };
    let run = job();
    tokio::spawn(async move {
        let _permit = permit;
        match tokio::time::timeout(timeout, run).await {
            Ok(()) => Outcome::Finished,
            Err(_) => {
                // dropping the job's future (done by the timeout) cancels it
                error!("job '{name}' ran past its {timeout:?} timeout and was cancelled");
                Outcome::TimedOut
            }
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use clokwerk::{AsyncScheduler, TimeUnits};
    use std::sync::{
        Mutex, Once,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    };
    use tokio::time::{Instant, sleep};

    /// Log lines captured by [`capture_logs`], as "LEVEL message".
    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct Capture;

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }

        fn log(&self, record: &log::Record) {
            LINES
                .lock()
                .unwrap()
                .push(format!("{} {}", record.level(), record.args()));
        }

        fn flush(&self) {}
    }

    static CAPTURE: Capture = Capture;

    /// Send log lines to [`LINES`]; safe to call from every test.
    pub(crate) fn capture_logs() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            log::set_logger(&CAPTURE).expect("no other logger is installed in these tests");
            log::set_max_level(log::LevelFilter::Warn);
        });
    }

    /// The captured log lines that mention `needle`.
    pub(crate) fn logged(needle: &str) -> Vec<String> {
        LINES
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.contains(needle))
            .cloned()
            .collect()
    }

    /// A job that counts how often it started and finished; each run sleeps for `takes`.
    fn counted_job(
        takes: Duration,
        started: &Arc<AtomicUsize>,
        finished: &Arc<AtomicUsize>,
    ) -> impl FnMut() -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> + Send + 'static {
        let started = Arc::clone(started);
        let finished = Arc::clone(finished);
        move || {
            let started = Arc::clone(&started);
            let finished = Arc::clone(&finished);
            Box::pin(async move {
                started.fetch_add(1, SeqCst);
                sleep(takes).await;
                finished.fetch_add(1, SeqCst);
            })
        }
    }

    /// The polling loop from `main`, for `how_long`, failing the test if it gets stuck.
    async fn poll_scheduler(scheduler: &mut AsyncScheduler<chrono::Utc>, how_long: Duration) {
        let end = Instant::now() + how_long;
        tokio::time::timeout(how_long + Duration::from_secs(5), async {
            while Instant::now() < end {
                scheduler.run_pending().await;
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("the scheduler loop got stuck behind a job");
    }

    #[tokio::test]
    async fn fast_job_is_not_held_back_by_a_slow_job() {
        let slow_started = Arc::new(AtomicUsize::new(0));
        let slow_finished = Arc::new(AtomicUsize::new(0));
        let fast_runs = Arc::new(AtomicUsize::new(0));
        let mut scheduler = AsyncScheduler::with_tz(chrono::Utc);
        scheduler.every(1.seconds()).run(guarded(
            "ac1 slow job",
            Duration::from_secs(120),
            counted_job(Duration::from_secs(60), &slow_started, &slow_finished),
        ));
        scheduler.every(1.seconds()).run(guarded(
            "ac1 fast job",
            Duration::from_secs(10),
            counted_job(Duration::ZERO, &fast_runs, &Arc::new(AtomicUsize::new(0))),
        ));

        poll_scheduler(&mut scheduler, Duration::from_millis(3500)).await;

        assert!(
            fast_runs.load(SeqCst) >= 2,
            "the fast job ran {} times",
            fast_runs.load(SeqCst)
        );
        assert_eq!(slow_started.load(SeqCst), 1, "the slow job started once");
        assert_eq!(
            slow_finished.load(SeqCst),
            0,
            "the slow job is still running"
        );
    }

    #[tokio::test]
    async fn a_job_still_running_is_not_started_again() {
        const NAME: &str = "ac2 overlapping job";
        capture_logs();
        let running = Arc::new(AtomicUsize::new(0));
        let most_at_once = Arc::new(AtomicUsize::new(0));
        let runs = Arc::new(AtomicUsize::new(0));
        let mut job = {
            let (running, most_at_once, runs) = (
                Arc::clone(&running),
                Arc::clone(&most_at_once),
                Arc::clone(&runs),
            );
            move || {
                let (running, most_at_once, runs) = (
                    Arc::clone(&running),
                    Arc::clone(&most_at_once),
                    Arc::clone(&runs),
                );
                async move {
                    runs.fetch_add(1, SeqCst);
                    let now = running.fetch_add(1, SeqCst) + 1;
                    most_at_once.fetch_max(now, SeqCst);
                    sleep(Duration::from_millis(300)).await;
                    running.fetch_sub(1, SeqCst);
                }
            }
        };
        let guard = Arc::new(Semaphore::new(1));
        let timeout = Duration::from_secs(5);

        let (first_three, after) = tokio::time::timeout(Duration::from_secs(5), async {
            let first = start(NAME, timeout, &guard, &mut job);
            let second = start(NAME, timeout, &guard, &mut job);
            let third = start(NAME, timeout, &guard, &mut job);
            let first_three = [
                first.await.unwrap(),
                second.await.unwrap(),
                third.await.unwrap(),
            ];
            let after = start(NAME, timeout, &guard, &mut job).await.unwrap();
            (first_three, after)
        })
        .await
        .expect("the starts got stuck");

        assert_eq!(
            first_three,
            [Outcome::Finished, Outcome::Skipped, Outcome::Skipped]
        );
        assert_eq!(
            after,
            Outcome::Finished,
            "it runs again once the first run ended"
        );
        assert_eq!(most_at_once.load(SeqCst), 1, "never two runs at once");
        assert_eq!(runs.load(SeqCst), 2);
        let warnings = logged(NAME);
        assert_eq!(
            warnings.len(),
            2,
            "one warning per skipped run: {warnings:?}"
        );
        assert!(
            warnings.iter().all(|line| line.starts_with("WARN")
                && line.contains("still running, skipping this run"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn finish_waits_for_short_jobs_and_lets_none_start() {
        const SHORT: &str = "stop short job";
        const LONG: &str = "stop long job";
        capture_logs();
        let (started, finished) = (Arc::default(), Arc::default());
        let mut short = counted_job(Duration::from_secs(2), &started, &finished);
        let mut long = counted_job(Duration::from_secs(600), &started, &finished);
        let guards = [
            (LONG, Arc::new(Semaphore::new(1))),
            (SHORT, Arc::new(Semaphore::new(1))),
        ];
        let hour = Duration::from_secs(3600);
        let _long = start(LONG, hour, &guards[0].1, &mut long);
        let _short = start(SHORT, hour, &guards[1].1, &mut short);

        let before = Instant::now();
        finish_all(&guards, Duration::from_secs(10)).await;

        assert_eq!(before.elapsed(), Duration::from_secs(10));
        assert_eq!(finished.load(SeqCst), 1, "the short job ended");
        assert!(logged(SHORT).is_empty());
        assert_eq!(logged(LONG).len(), 1);
        let again = start(SHORT, hour, &guards[1].1, &mut short).await.unwrap();
        assert_eq!(again, Outcome::Skipped);
        assert_eq!(started.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn a_hung_job_is_cancelled_logged_and_runs_again() {
        const NAME: &str = "ac3 hung job";
        capture_logs();

        /// Sets its flag when dropped, i.e. when the run that owns it is cancelled.
        struct SetOnDrop(Arc<AtomicBool>);
        impl Drop for SetOnDrop {
            fn drop(&mut self) {
                self.0.store(true, SeqCst);
            }
        }

        let cancelled = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut job = {
            let (cancelled, calls) = (Arc::clone(&cancelled), Arc::clone(&calls));
            move || {
                let first = calls.fetch_add(1, SeqCst) == 0;
                let cancelled = Arc::clone(&cancelled);
                async move {
                    if first {
                        let _owned = SetOnDrop(cancelled);
                        std::future::pending::<()>().await;
                    }
                }
            }
        };
        let guard = Arc::new(Semaphore::new(1));
        let timeout = Duration::from_millis(200);

        let hung = tokio::time::timeout(
            Duration::from_secs(5),
            start(NAME, timeout, &guard, &mut job),
        )
        .await
        .expect("the hung job was never cancelled")
        .unwrap();
        assert_eq!(hung, Outcome::TimedOut);
        assert!(cancelled.load(SeqCst), "the hung run was dropped");
        let errors = logged(NAME);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with("ERROR"), "{errors:?}");
        assert!(errors[0].contains("200ms") && errors[0].contains("cancelled"));

        let next = tokio::time::timeout(
            Duration::from_secs(5),
            start(NAME, timeout, &guard, &mut job),
        )
        .await
        .expect("the next run got stuck")
        .unwrap();
        assert_eq!(next, Outcome::Finished, "the guard was released");
        assert_eq!(calls.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn startup_run_does_not_delay_the_scheduler() {
        let slow_started = Arc::new(AtomicUsize::new(0));
        let slow_finished = Arc::new(AtomicUsize::new(0));
        let fast_runs = Arc::new(AtomicUsize::new(0));

        // as in main: run the slow job once at start-up, then schedule the same closure
        let mut slow = guarded(
            "ac4 slow job",
            Duration::from_secs(120),
            counted_job(Duration::from_secs(60), &slow_started, &slow_finished),
        );
        tokio::time::timeout(Duration::from_millis(100), slow())
            .await
            .expect("the start-up run held up start-up");
        sleep(Duration::from_millis(10)).await;
        assert_eq!(slow_started.load(SeqCst), 1, "the start-up run is going");

        let mut scheduler = AsyncScheduler::with_tz(chrono::Utc);
        scheduler.every(1.seconds()).run(slow);
        scheduler.every(1.seconds()).run(guarded(
            "ac4 fast job",
            Duration::from_secs(10),
            counted_job(Duration::ZERO, &fast_runs, &Arc::new(AtomicUsize::new(0))),
        ));

        poll_scheduler(&mut scheduler, Duration::from_millis(2500)).await;

        assert!(fast_runs.load(SeqCst) >= 1, "the fast job ran");
        assert_eq!(
            slow_started.load(SeqCst),
            1,
            "the scheduled ticks were skipped while the start-up run went on"
        );
        assert_eq!(slow_finished.load(SeqCst), 0);
    }
}

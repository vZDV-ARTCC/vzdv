//! vZDV website background task runner.

use clap::Parser;
use clokwerk::{AsyncScheduler, TimeUnits};
use log::{debug, error, info, warn};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{Mutex, Semaphore};
use vzdv::{general_setup, shutdown_signal};

mod activity;
mod atis;
mod currency;
mod jobs;
mod no_show_expiration;
mod roster;
mod sessions;
mod solo_cert;
mod traffic_tracking;

/// How often the full activity true-up runs, in hours. It also runs once at start-up.
const FULL_ACTIVITY_SYNC_HOURS: u32 = 2;

/// Longest wait, when stopping, for the jobs still running. With `vzdv::db::close`'s own,
/// it has to fit in the `stop_grace_period` of `compose.yaml`.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

/// vZDV task runner.
#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Load the config from a specific file.
    ///
    /// [default: vzdv.toml]
    #[arg(long)]
    config: Option<PathBuf>,

    /// Enable debug logging
    #[arg(short, long)]
    debug: bool,
}

/// Entrypoint.
#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let (config, db) = general_setup(cli.debug, "vzdv_tasks", cli.config).await;
    let config = Arc::new(config);
    let db = Arc::new(db);
    let mut scheduler = AsyncScheduler::with_tz(chrono::Utc);

    /*
     * Semaphores are used to prevent partial updating of roster and
     * activity to happen at the same time as the updating of the
     * *full* roster and activity. In the previous design, this wasn't
     * needed as the partial and full updates were never performed
     * at the same time, but they can with this scheduler, so a
     * mechanism is needed to ensure that the two async tasks
     * don't collide with each other.
     */

    let roster_semaphore = Arc::new(Semaphore::new(1));
    let activity_semaphore = Arc::new(Semaphore::new(1));
    let recent_offline = Arc::new(Mutex::new(activity::RecentlyOffline::default()));

    // every hour, delete expired website sessions; one also runs at start-up
    {
        let db = Arc::clone(&db);
        let session_purge_task = move || {
            let db = Arc::clone(&db);
            async move {
                debug!("Session purge tick");
                sessions::purge_expired(&db).await;
            }
        };
        let mut session_purge =
            jobs::guarded("session purge", Duration::from_mins(5), session_purge_task);
        // Run one at startup, in the background; the scheduled runs share its guard
        session_purge().await;
        scheduler.every(1.hour()).run(session_purge);
    }

    // every 5 minutes, partial roster update
    {
        let db = Arc::clone(&db);
        let roster_semaphore = Arc::clone(&roster_semaphore);
        let job = move || {
            let db = Arc::clone(&db);
            let roster_semaphore = Arc::clone(&roster_semaphore);
            async move {
                debug!("Partial roster update tick");
                // don't try to do a partial update when the full update is processing
                let Ok(_permit) = roster_semaphore.try_acquire() else {
                    return;
                };
                if let Err(e) = roster::partial_update_roster(&db).await {
                    error!("Error partial updating roster: {e}")
                }
            }
        };
        scheduler.every(5.minutes()).run(jobs::guarded(
            "partial roster update",
            Duration::from_mins(4),
            job,
        ));
    }

    // every 2 hours, full roster update
    {
        let db = Arc::clone(&db);
        let config = Arc::clone(&config);
        let roster_semaphore = Arc::clone(&roster_semaphore);
        let job = move || {
            let db = Arc::clone(&db);
            let config = Arc::clone(&config);
            let roster_semaphore = Arc::clone(&roster_semaphore);
            async move {
                debug!("Full roster update tick");
                // lock the semaphore while updating the whole roster
                let permit = roster_semaphore.acquire().await.unwrap();
                info!("Querying roster");
                let mut removed = Vec::new();
                match roster::update_roster(&config, &db, &mut removed).await {
                    Ok(_) => info!("Roster update successful"),
                    Err(e) => error!("Error updating roster: {e}"),
                }
                // the roster is stored; don't keep a partial update waiting for the report
                drop(permit);
                roster::report_removed(&config, &removed).await;
            }
        };
        scheduler.every(2.hours()).run(jobs::guarded(
            "full roster update",
            Duration::from_mins(30),
            job,
        ));
    }

    // every 15 minutes, partial activity check
    {
        let db = Arc::clone(&db);
        let config = Arc::clone(&config);
        let activity_semaphore = Arc::clone(&activity_semaphore);
        let recent_offline = Arc::clone(&recent_offline);
        let job = move || {
            let db = Arc::clone(&db);
            let config = Arc::clone(&config);
            let activity_semaphore = Arc::clone(&activity_semaphore);
            let recent_offline = Arc::clone(&recent_offline);
            async move {
                debug!("Partial activity sync tick");
                // don't try to do a partial update when the full update is processing
                let Ok(_sem) = activity_semaphore.try_acquire() else {
                    return;
                };
                if let Err(e) = activity::update_online_controller_activity(
                    &activity::LiveVatsim,
                    &config,
                    &db,
                    &recent_offline,
                )
                .await
                {
                    error!("Error updating partial activity: {e}");
                }
            }
        };
        scheduler.every(15.minutes()).run(jobs::guarded(
            "partial activity sync",
            Duration::from_mins(10),
            job,
        ));
    }

    // every 2 hours (FULL_ACTIVITY_SYNC_HOURS), full activity sync; one also runs at start-up
    {
        let db = Arc::clone(&db);
        let config = Arc::clone(&config);
        let activity_semaphore = Arc::clone(&activity_semaphore);
        let full_sync_task = move || {
            let db = Arc::clone(&db);
            let config = Arc::clone(&config);
            let activity_semaphore = Arc::clone(&activity_semaphore);
            async move {
                debug!("Full activity sync tick");
                // lock the semaphore while updating the whole activity table
                let _sem = activity_semaphore.acquire().await.unwrap();
                info!("Updating all activity");
                match activity::true_up_all_controllers_activity(
                    &activity::LiveVatsim,
                    &config,
                    &db,
                )
                .await
                {
                    Ok(_) => info!("Full activity update successful"),
                    Err(e) => error!("Error updating full activity: {e}"),
                }
            }
        };
        let mut full_sync = jobs::guarded(
            "full activity sync",
            Duration::from_mins(90),
            full_sync_task,
        );
        // Run one at startup, in the background; the scheduled runs share its guard
        full_sync().await;
        scheduler
            .every(FULL_ACTIVITY_SYNC_HOURS.hours())
            .run(full_sync);
    }

    // every 30 minutes, solo cert expiration check
    {
        let db = Arc::clone(&db);
        let job = move || {
            let db = Arc::clone(&db);
            async move {
                debug!("Solo cert expiration tick");
                if let Err(e) = solo_cert::check_expired(&db).await {
                    error!("Error checking for solo cert expiration: {e}");
                }
            }
        };
        scheduler.every(30.minutes()).run(jobs::guarded(
            "solo cert expiration",
            Duration::from_mins(10),
            job,
        ));
    }

    // every 12 hours, no show expiration check
    {
        let db = Arc::clone(&db);
        let job = move || {
            let db = Arc::clone(&db);
            async move {
                if let Err(e) = no_show_expiration::check_expired(&db).await {
                    error!("Error checking for no-show expiration: {e}");
                }
            }
        };
        scheduler.every(12.hours()).run(jobs::guarded(
            "no-show expiration",
            Duration::from_mins(10),
            job,
        ));
    }

    // every 5 minutes, check which ATISes are online and clean up ATIS data
    {
        let db = Arc::clone(&db);
        let job = move || {
            let db = Arc::clone(&db);
            async move {
                debug!("ATIS cleanup tick");
                if let Err(e) = atis::check_online(&db).await {
                    warn!("Could not check which ATISes are online: {e}");
                }
                if let Err(e) = atis::cleanup(&db).await {
                    error!("Error cleaning up ATIS data: {e}");
                }
            }
        };
        scheduler.every(5.minutes()).run(jobs::guarded(
            "ATIS cleanup",
            Duration::from_mins(4),
            job,
        ));
    }

    // every 24 hours, check if activity reminders need to be sent out
    {
        let db = Arc::clone(&db);
        let config = Arc::clone(&config);
        let job = move || {
            let db = Arc::clone(&db);
            let config = Arc::clone(&config);
            async move {
                debug!("Activity warning check tick");
                if let Err(e) = currency::reminders(&config, &db).await {
                    error!("Error sending currency reminder emails: {e}");
                }
            }
        };
        scheduler.every(24.hours()).run(jobs::guarded(
            "currency reminders",
            Duration::from_mins(30),
            job,
        ));
    }

    let run_scheduler = async {
        info!("Waiting 5 seconds before kicking off the scheduler");
        tokio::time::sleep(Duration::from_secs(5)).await;
        info!("Starting scheduler");

        // poll the scheduler
        loop {
            scheduler.run_pending().await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    tokio::select! {
        () = run_scheduler => {},
        () = shutdown_signal() => {},
    }

    // let a short job end, so it isn't cut between sending an email and writing it down;
    // a long one (the full activity sync) is cut, and starts over at the next start
    jobs::finish(STOP_TIMEOUT).await;
    vzdv::db::close(&db).await;
}

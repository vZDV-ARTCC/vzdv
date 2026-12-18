//! One reader of the VATSIM v3 data feed per process, shared by every caller.
//!
//! The feed is about 2 MB and VATSIM renews it every 15 seconds. Every caller
//! reads it through [`feed()`], which downloads it at most once per
//! [`FEED_TTL`] with one HTTP client, one download at a time: callers that
//! arrive during a download wait for it and get its result. The status file
//! is read only to learn the feed's URL, and again only after a failure.

use crate::{GENERAL_HTTP_CLIENT, config::Config};
use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};
use log::{debug, info, warn};
use serde::Deserialize;
use std::{
    fmt,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use vatsim_utils::models::V3ResponseData;

/// How long one download of the feed is used: the feed's own
/// `cache-control: max-age=15`, the owner's value.
pub const FEED_TTL: Duration = Duration::from_secs(15);
/// Longest wait for the status file and the feed together.
pub const FEED_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the last good feed is still handed out, marked stale, while the
/// feed can't be read.
pub const FEED_MAX_STALE: Duration = Duration::from_secs(5 * 60);
/// The VATSIM status file, which lists the data feed's URL.
pub const DEFAULT_STATUS_URL: &str = "https://status.vatsim.net/status.json";

/// One download of the feed.
pub struct FeedSnapshot {
    body: Vec<u8>,
    fetched_at: DateTime<Utc>,
    /// Parsed on first use, then shared: a caller that reads the body with
    /// its own types (the IDS) doesn't pay for it.
    v3: OnceLock<Result<Arc<V3ResponseData>, String>>,
}

impl FeedSnapshot {
    pub fn new(body: Vec<u8>, fetched_at: DateTime<Utc>) -> Self {
        Self {
            body,
            fetched_at,
            v3: OnceLock::new(),
        }
    }

    /// The feed's JSON as downloaded.
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// When the feed was downloaded.
    pub fn fetched_at(&self) -> DateTime<Utc> {
        self.fetched_at
    }

    /// The feed as `vatsim_utils` types, with its pilots and controllers
    /// sorted by callsign as `Vatsim::get_v3_data` returns them.
    pub fn v3(&self) -> Result<Arc<V3ResponseData>> {
        self.v3
            .get_or_init(|| parse_v3(&self.body))
            .clone()
            .map_err(anyhow::Error::msg)
    }
}

impl fmt::Debug for FeedSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeedSnapshot")
            .field("bytes", &self.body.len())
            .field("fetched_at", &self.fetched_at)
            .finish_non_exhaustive()
    }
}

fn parse_v3(body: &[u8]) -> Result<Arc<V3ResponseData>, String> {
    let mut data: V3ResponseData = serde_json::from_slice(body)
        .map_err(|e| format!("could not parse the VATSIM data feed: {e}"))?;
    data.pilots.sort_by(|a, b| a.callsign.cmp(&b.callsign));
    data.controllers.sort_by(|a, b| a.callsign.cmp(&b.callsign));
    Ok(Arc::new(data))
}

/// A caller's answer from the reader.
#[derive(Debug, Clone)]
pub struct FeedRead {
    pub snapshot: Arc<FeedSnapshot>,
    /// The feed couldn't be read lately: this is the last good download, up
    /// to [`FEED_MAX_STALE`] old.
    pub stale: bool,
}

/// The reader's timings; [`Default`] gives the constants above.
#[derive(Debug, Clone, Copy)]
pub struct FeedLimits {
    pub ttl: Duration,
    pub fetch_timeout: Duration,
    pub max_stale: Duration,
}

impl Default for FeedLimits {
    fn default() -> Self {
        Self {
            ttl: FEED_TTL,
            fetch_timeout: FEED_FETCH_TIMEOUT,
            max_stale: FEED_MAX_STALE,
        }
    }
}

#[derive(Debug, Default)]
struct State {
    /// From the status file; reused until a download fails.
    feed_url: Option<String>,
    /// The last good download and when it finished.
    good: Option<(Instant, Arc<FeedSnapshot>)>,
    /// When the last download finished, good or not.
    last_attempt: Option<Instant>,
    /// Why the last download failed, if it did.
    last_error: Option<String>,
}

impl State {
    fn answer(&self, max_stale: Duration) -> Result<FeedRead> {
        match (&self.last_error, &self.good) {
            (None, Some((_, snapshot))) => Ok(FeedRead {
                snapshot: snapshot.clone(),
                stale: false,
            }),
            (Some(_), Some((at, snapshot))) if at.elapsed() < max_stale => Ok(FeedRead {
                snapshot: snapshot.clone(),
                stale: true,
            }),
            (Some(e), _) => Err(anyhow!("could not read the VATSIM data feed: {e}")),
            (None, None) => Err(anyhow!("the VATSIM data feed hasn't been read yet")),
        }
    }
}

/// Reads the feed for every caller in the process; see the module docs.
#[derive(Debug)]
pub struct FeedReader {
    client: reqwest::Client,
    status_url: String,
    limits: FeedLimits,
    state: Mutex<State>,
}

impl FeedReader {
    pub fn new(client: reqwest::Client, status_url: impl Into<String>, limits: FeedLimits) -> Self {
        Self {
            client,
            status_url: status_url.into(),
            limits,
            state: Mutex::new(State::default()),
        }
    }

    /// The latest feed, downloaded at most once per TTL. A failed download
    /// is also kept for the TTL, so an outage doesn't make every caller retry.
    ///
    /// When the feed can't be read, the last good download is handed out
    /// marked stale for up to the max stale time, then it's an error.
    pub async fn read(&self) -> Result<FeedRead> {
        // Holding the lock through the download is the single flight: callers
        // arriving meanwhile wait here, then answer from what it stored.
        let mut state = self.state.lock().await;
        if state
            .last_attempt
            .is_none_or(|at| at.elapsed() >= self.limits.ttl)
        {
            self.refresh(&mut state).await;
        }
        state.answer(self.limits.max_stale)
    }

    /// The feed's data, fresh or (while the feed can't be read) stale.
    pub async fn v3(&self) -> Result<Arc<V3ResponseData>> {
        self.read().await?.snapshot.v3()
    }

    /// The feed's data, only if it's fresh: for callers that act on who is
    /// online now.
    pub async fn fresh_v3(&self) -> Result<Arc<V3ResponseData>> {
        let read = self.read().await?;
        if read.stale {
            bail!(
                "could not read the VATSIM data feed; the last good one, from {}, is stale",
                read.snapshot.fetched_at().format("%H:%M:%SZ")
            );
        }
        read.snapshot.v3()
    }

    async fn refresh(&self, state: &mut State) {
        let timeout = self.limits.fetch_timeout;
        let fetched = tokio::time::timeout(timeout, self.fetch(&mut state.feed_url))
            .await
            .unwrap_or_else(|_| Err(anyhow!("timed out after {timeout:?}")));
        // Set only once the download has finished: a caller dropped mid-download
        // (e.g. its request timed out) leaves the next caller free to retry.
        let now = Instant::now();
        state.last_attempt = Some(now);
        match fetched {
            Ok(snapshot) => {
                debug!("Read the VATSIM data feed: {} bytes", snapshot.body.len());
                state.good = Some((now, Arc::new(snapshot)));
                state.last_error = None;
            }
            Err(e) => {
                let e = format!("{e:#}");
                warn!("Could not read the VATSIM data feed: {e}");
                state.feed_url = None;
                state.last_error = Some(e);
            }
        }
    }

    async fn fetch(&self, feed_url: &mut Option<String>) -> Result<FeedSnapshot> {
        let url = match feed_url.clone() {
            Some(url) => url,
            None => {
                let url = self.read_status().await?;
                *feed_url = Some(url.clone());
                url
            }
        };
        let body = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        // A 200 with an error page is no feed; checking costs no allocations.
        serde_json::from_slice::<serde::de::IgnoredAny>(&body)
            .map_err(|e| anyhow!("the data feed at {url} isn't JSON: {e}"))?;
        Ok(FeedSnapshot::new(Vec::from(body), Utc::now()))
    }

    /// The feed's URL, from the status file.
    async fn read_status(&self) -> Result<String> {
        #[derive(Deserialize)]
        struct Status {
            data: StatusData,
        }
        #[derive(Deserialize)]
        struct StatusData {
            v3: Vec<String>,
        }
        let status: Status = self
            .client
            .get(&self.status_url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let Some(url) = status.data.v3.into_iter().next() else {
            bail!("the VATSIM status file lists no v3 data feed");
        };
        debug!("The VATSIM data feed is at {url}");
        Ok(url)
    }
}

static FEED: OnceLock<FeedReader> = OnceLock::new();

/// Set up the process's reader from the config. Called by `general_setup`.
pub fn configure(config: &Config) {
    let status_url = config
        .vatsim
        .status_url
        .as_deref()
        .unwrap_or(DEFAULT_STATUS_URL);
    let reader = FeedReader::new(
        GENERAL_HTTP_CLIENT.clone(),
        status_url,
        FeedLimits::default(),
    );
    if FEED.set(reader).is_err() {
        warn!("The VATSIM feed reader was already set up; keeping it");
    } else if status_url != DEFAULT_STATUS_URL {
        info!("Reading the VATSIM status file from {status_url}");
    }
}

/// The process's reader: as [`configure`] set it up, else with the default
/// status file (e.g. in tests).
pub fn feed() -> &'static FeedReader {
    FEED.get_or_init(|| {
        FeedReader::new(
            GENERAL_HTTP_CLIENT.clone(),
            DEFAULT_STATUS_URL,
            FeedLimits::default(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::SocketAddr,
        sync::atomic::{AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering},
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        task::JoinHandle,
        time::sleep,
    };
    use vatsim_utils::models::{Controller, GeneralData, Pilot};

    const OK: u8 = 0;
    /// Both files answer 500.
    const ERROR: u8 = 1;
    /// The status file is fine; the feed is a 200 with an HTML page.
    const HTML: u8 = 2;

    /// A VATSIM status file and data feed on localhost that count their downloads.
    struct FakeVatsim {
        addr: SocketAddr,
        status_hits: AtomicUsize,
        feed_hits: AtomicUsize,
        /// The feed's version, in `general.connected_clients`.
        version: AtomicI64,
        mode: AtomicU8,
        /// How long the feed takes to answer.
        delay_ms: AtomicU64,
    }

    impl FakeVatsim {
        async fn start() -> Arc<Self> {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let server = Arc::new(Self {
                addr: listener.local_addr().unwrap(),
                status_hits: AtomicUsize::new(0),
                feed_hits: AtomicUsize::new(0),
                version: AtomicI64::new(1),
                mode: AtomicU8::new(OK),
                delay_ms: AtomicU64::new(0),
            });
            let accepting = server.clone();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(accepting.clone().answer(stream));
                }
            });
            server
        }

        fn reader(&self, limits: FeedLimits) -> Arc<FeedReader> {
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let status_url = format!("http://{}/status.json", self.addr);
            Arc::new(FeedReader::new(client, status_url, limits))
        }

        /// Downloads of the status file and of the feed.
        fn hits(&self) -> (usize, usize) {
            (
                self.status_hits.load(Ordering::SeqCst),
                self.feed_hits.load(Ordering::SeqCst),
            )
        }

        fn set(&self, mode: u8, version: i64, delay: Duration) {
            self.mode.store(mode, Ordering::SeqCst);
            self.version.store(version, Ordering::SeqCst);
            self.delay_ms
                .store(delay.as_millis() as u64, Ordering::SeqCst);
        }

        async fn answer(self: Arc<Self>, mut stream: TcpStream) {
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let path = String::from_utf8_lossy(&request)
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let (status, body) = match path.as_str() {
                "/status.json" => {
                    self.status_hits.fetch_add(1, Ordering::SeqCst);
                    let feed = format!("http://{}/feed.json", self.addr);
                    let body = serde_json::json!({"data": {"v3": [feed], "transceivers": ["x"]}});
                    ("200 OK", body.to_string().into_bytes())
                }
                "/feed.json" => {
                    self.feed_hits.fetch_add(1, Ordering::SeqCst);
                    sleep(Duration::from_millis(self.delay_ms.load(Ordering::SeqCst))).await;
                    if self.mode.load(Ordering::SeqCst) == HTML {
                        ("200 OK", b"<html><body>Maintenance</body></html>".to_vec())
                    } else {
                        let data = V3ResponseData {
                            general: GeneralData {
                                connected_clients: self.version.load(Ordering::SeqCst),
                                ..Default::default()
                            },
                            ..Default::default()
                        };
                        ("200 OK", serde_json::to_vec(&data).unwrap())
                    }
                }
                _ => ("404 Not Found", Vec::new()),
            };
            let (status, body) = if self.mode.load(Ordering::SeqCst) == ERROR {
                ("500 Internal Server Error", b"oops".to_vec())
            } else {
                (status, body)
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            // the caller may be gone (an aborted read)
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        }
    }

    fn limits(ttl: Duration) -> FeedLimits {
        FeedLimits {
            ttl,
            fetch_timeout: Duration::from_secs(5),
            max_stale: Duration::from_secs(60),
        }
    }

    fn version(read: &FeedRead) -> i64 {
        read.snapshot.v3().unwrap().general.connected_clients
    }

    fn spawn_reads(reader: &Arc<FeedReader>, count: usize) -> Vec<JoinHandle<Result<FeedRead>>> {
        (0..count)
            .map(|_| {
                let reader = reader.clone();
                tokio::spawn(async move { reader.read().await })
            })
            .collect()
    }

    async fn join(handles: Vec<JoinHandle<Result<FeedRead>>>) -> Vec<FeedRead> {
        let mut reads = Vec::new();
        for handle in handles {
            reads.push(handle.await.unwrap().unwrap());
        }
        reads
    }

    /// AC1: many concurrent reads inside the TTL make one download.
    #[tokio::test]
    async fn concurrent_reads_make_one_download() {
        let server = FakeVatsim::start().await;
        let reader = server.reader(limits(Duration::from_secs(30)));
        let reads = join(spawn_reads(&reader, 50)).await;
        assert_eq!(server.hits(), (1, 1));
        assert_eq!(reads.len(), 50);
        for read in &reads {
            assert!(!read.stale);
            assert!(Arc::ptr_eq(&read.snapshot, &reads[0].snapshot));
        }
        // the data is parsed once and shared
        assert!(Arc::ptr_eq(
            &reads[0].snapshot.v3().unwrap(),
            &reads[49].snapshot.v3().unwrap()
        ));
        // later reads inside the TTL don't download either
        let later = reader.read().await.unwrap();
        assert!(Arc::ptr_eq(&later.snapshot, &reads[0].snapshot));
        assert_eq!(server.hits(), (1, 1));
    }

    /// AC2: after the TTL one read refreshes, and the reads arriving during
    /// that refresh wait for it instead of starting another.
    #[tokio::test]
    async fn one_refresh_after_the_ttl_serves_the_reads_waiting_on_it() {
        let ttl = Duration::from_millis(300);
        let server = FakeVatsim::start().await;
        let reader = server.reader(limits(ttl));
        let first = reader.read().await.unwrap();
        assert_eq!(version(&first), 1);

        sleep(ttl + Duration::from_millis(50)).await;
        server.set(OK, 2, Duration::from_millis(200));
        let mut handles = spawn_reads(&reader, 1);
        sleep(Duration::from_millis(50)).await;
        assert_eq!(server.hits(), (1, 2), "the refresh is under way");
        handles.extend(spawn_reads(&reader, 9));
        let reads = join(handles).await;

        assert_eq!(server.hits(), (1, 2), "one refresh, the feed's URL reused");
        assert_eq!(reads.len(), 10);
        for read in &reads {
            assert!(!read.stale);
            assert_eq!(version(read), 2);
            assert!(Arc::ptr_eq(&read.snapshot, &reads[0].snapshot));
        }
        assert!(!Arc::ptr_eq(&reads[0].snapshot, &first.snapshot));
    }

    /// AC3 (a): a failure with nothing read yet is a clear error, and is kept
    /// for the TTL instead of every caller retrying.
    #[tokio::test]
    async fn a_failure_before_any_good_read_is_an_error() {
        let server = FakeVatsim::start().await;
        server.set(ERROR, 1, Duration::ZERO);
        let reader = server.reader(limits(Duration::from_secs(30)));
        let error = reader.read().await.unwrap_err().to_string();
        assert!(
            error.starts_with("could not read the VATSIM data feed: "),
            "{error}"
        );
        assert!(error.contains("500"), "{error}");
        assert_eq!(server.hits(), (1, 0));

        assert!(reader.read().await.is_err());
        assert!(reader.v3().await.is_err());
        assert!(reader.fresh_v3().await.is_err());
        assert_eq!(server.hits(), (1, 0), "no retry inside the TTL");
    }

    /// AC3 (b, c): while the feed can't be read the last good one is handed
    /// out marked stale, up to the max stale time; then it's an error. After
    /// a failure the status file is read again.
    #[tokio::test]
    async fn the_last_good_feed_is_stale_then_gone() {
        let ttl = Duration::from_millis(200);
        let server = FakeVatsim::start().await;
        let reader = server.reader(FeedLimits {
            max_stale: Duration::from_secs(2),
            ..limits(ttl)
        });
        let good = reader.read().await.unwrap();
        assert_eq!(version(&good), 1);

        sleep(ttl + Duration::from_millis(50)).await;
        server.set(ERROR, 2, Duration::ZERO);
        let stale = reader.read().await.unwrap();
        assert!(stale.stale);
        assert!(Arc::ptr_eq(&stale.snapshot, &good.snapshot));
        assert_eq!(reader.v3().await.unwrap().general.connected_clients, 1);
        let error = reader.fresh_v3().await.unwrap_err().to_string();
        assert!(error.contains("stale"), "{error}");
        assert_eq!(server.hits(), (1, 2));

        sleep(ttl + Duration::from_millis(50)).await;
        assert!(reader.read().await.unwrap().stale);
        assert_eq!(server.hits(), (2, 2), "the status file is read again");

        sleep(Duration::from_millis(2000)).await;
        let error = reader.read().await.unwrap_err().to_string();
        assert!(error.contains("500"), "{error}");
        assert!(reader.v3().await.is_err());

        // and it recovers
        sleep(ttl + Duration::from_millis(50)).await;
        server.set(OK, 3, Duration::ZERO);
        let read = reader.read().await.unwrap();
        assert!(!read.stale);
        assert_eq!(version(&read), 3);
        assert_eq!(
            reader.fresh_v3().await.unwrap().general.connected_clients,
            3
        );
    }

    /// AC3 (d): a 200 with an HTML page is a failure.
    #[tokio::test]
    async fn an_html_page_is_no_feed() {
        let server = FakeVatsim::start().await;
        server.set(HTML, 1, Duration::ZERO);
        let reader = server.reader(limits(Duration::from_secs(30)));
        let error = reader.read().await.unwrap_err().to_string();
        assert!(error.contains("isn't JSON"), "{error}");
        assert_eq!(server.hits(), (1, 1));
    }

    /// AC3 (e): a caller dropped mid-download leaves the next caller free to
    /// retry at once, even inside the TTL.
    #[tokio::test]
    async fn a_dropped_caller_leaves_the_next_free_to_retry() {
        let server = FakeVatsim::start().await;
        server.set(OK, 1, Duration::from_millis(500));
        let reader = server.reader(limits(Duration::from_secs(30)));
        let dropped = spawn_reads(&reader, 1).pop().unwrap();
        sleep(Duration::from_millis(100)).await;
        dropped.abort();
        assert!(dropped.await.unwrap_err().is_cancelled());

        server.set(OK, 2, Duration::ZERO);
        let read = reader.read().await.unwrap();
        assert!(!read.stale);
        assert_eq!(version(&read), 2);
        assert_eq!(server.hits(), (1, 2), "the feed's URL is kept");
    }

    /// A download over the fetch timeout is a failure.
    #[tokio::test]
    async fn a_slow_download_times_out() {
        let server = FakeVatsim::start().await;
        server.set(OK, 1, Duration::from_millis(1000));
        let reader = server.reader(FeedLimits {
            fetch_timeout: Duration::from_millis(200),
            ..limits(Duration::from_secs(30))
        });
        let error = reader.read().await.unwrap_err().to_string();
        assert!(error.contains("timed out"), "{error}");
    }

    /// Reads that arrive while a download hangs wait for it and get its
    /// timeout: no read waits longer than the fetch timeout, and none retries.
    #[tokio::test]
    async fn reads_waiting_on_a_hung_download_get_its_timeout() {
        let server = FakeVatsim::start().await;
        server.set(OK, 1, Duration::from_secs(3600));
        let reader = server.reader(FeedLimits {
            fetch_timeout: Duration::from_millis(500),
            ..limits(Duration::from_secs(30))
        });
        let started = Instant::now();
        for read in spawn_reads(&reader, 20) {
            let error = read.await.unwrap().unwrap_err().to_string();
            assert!(error.contains("timed out"), "{error}");
        }
        let elapsed = started.elapsed();
        println!("20 reads behind a hung download answered after {elapsed:.2?}");
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
        assert_eq!(
            server.hits(),
            (1, 1),
            "one download; the waiters didn't retry"
        );
    }

    /// The data is sorted the way `Vatsim::get_v3_data` sorts it.
    #[test]
    fn the_data_is_sorted_by_callsign() {
        let callsign = |c: &str| c.to_string();
        let data = V3ResponseData {
            pilots: ["UAL2", "AAL1", "SWA3"]
                .map(|c| Pilot {
                    callsign: callsign(c),
                    ..Default::default()
                })
                .to_vec(),
            controllers: ["DEN_TWR", "DEN_APP", "DEN_GND"]
                .map(|c| Controller {
                    callsign: callsign(c),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        };
        let snapshot = FeedSnapshot::new(serde_json::to_vec(&data).unwrap(), Utc::now());
        let v3 = snapshot.v3().unwrap();
        let pilots: Vec<_> = v3.pilots.iter().map(|p| p.callsign.as_str()).collect();
        assert_eq!(pilots, ["AAL1", "SWA3", "UAL2"]);
        let controllers: Vec<_> = v3.controllers.iter().map(|c| c.callsign.as_str()).collect();
        assert_eq!(controllers, ["DEN_APP", "DEN_GND", "DEN_TWR"]);
        assert!(Arc::ptr_eq(&v3, &snapshot.v3().unwrap()));
        assert!(FeedSnapshot::new(b"[]".to_vec(), Utc::now()).v3().is_err());
    }
}

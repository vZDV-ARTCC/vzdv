//! The HTTP clients that reach VATSIM ask for gzip and decode it, and still work against a
//! server that never compresses.
//!
//! Two clients are covered:
//! - the shared feed reader, `vzdv::vatsim::feed::FeedReader` with `vzdv::GENERAL_HTTP_CLIENT`
//!   (reqwest 0.12), which reads the status file and the v3 data feed for every caller;
//! - a reqwest 0.11 client built exactly as vatsim_utils 0.5.5 builds its REST client
//!   (src/rest_api.rs), which still makes the ATC-session and rating-times calls.
//!
//! A local HTTP/1.1 server stands in for VATSIM. It answers each request on its own connection,
//! and records the path, the `Accept-Encoding` it saw and whether it answered with gzip.

use flate2::{Compression, write::GzEncoder};
use std::{io::Write, net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};
use vzdv::vatsim::feed::{FeedLimits, FeedReader};

const STATUS_PATH: &str = "/status.json";
const FEED_PATH: &str = "/v3/vatsim-data.json";

/// Made-up data shaped like a few fields of the VATSIM v3 feed.
const FEED_FIXTURE: &str = r#"{
  "general": {
    "version": 3,
    "update_timestamp": "2026-12-18T20:00:00.0000000Z",
    "connected_clients": 3,
    "unique_users": 3
  },
  "pilots": [
    {
      "cid": 1000001,
      "name": "Test Pilot One",
      "callsign": "TST101",
      "latitude": 39.8617,
      "longitude": -104.6731,
      "altitude": 5431,
      "groundspeed": 0,
      "transponder": "1200"
    },
    {
      "cid": 1000002,
      "name": "Test Pilot Two",
      "callsign": "TST202",
      "latitude": 40.1,
      "longitude": -105.2,
      "altitude": 24000,
      "groundspeed": 420,
      "transponder": "4521"
    }
  ],
  "controllers": [
    {
      "cid": 1000003,
      "name": "Test Controller",
      "callsign": "DEN_APP",
      "frequency": "126.375",
      "facility": 5,
      "rating": 5,
      "text_atis": null
    }
  ]
}"#;

#[derive(Clone, Copy)]
enum Mode {
    /// Answer with gzip when the request's `Accept-Encoding` contains gzip.
    GzipWhenAccepted,
    /// Never compress.
    NeverCompress,
}

/// One request, as the server saw and answered it.
#[derive(Debug)]
struct Seen {
    path: String,
    accept_encoding: Option<String>,
    answered_gzip: bool,
}

impl Seen {
    fn asked_for_gzip(&self) -> bool {
        self.accept_encoding
            .as_deref()
            .is_some_and(|v| v.contains("gzip"))
    }
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// Start a server that answers `requests` requests, each on its own connection, and return
/// its address and a handle to what it saw, in order.
async fn serve(mode: Mode, requests: usize) -> (SocketAddr, JoinHandle<Vec<Seen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut seen = Vec::new();
        for _ in 0..requests {
            let (stream, _) = listener.accept().await.unwrap();
            seen.push(answer(stream, addr, mode).await);
        }
        seen
    });
    (addr, server)
}

/// Answer one request: the status file (pointing at this server's feed) or the feed.
async fn answer(mut stream: TcpStream, addr: SocketAddr, mode: Mode) -> Seen {
    let mut request = Vec::new();
    let mut buf = [0u8; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await.unwrap();
        assert!(n > 0, "client closed before sending its request headers");
        request.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8(request).unwrap();
    let path = head
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let accept_encoding = head.lines().skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("accept-encoding")
            .then(|| value.trim().to_owned())
    });

    let plain = match path.as_str() {
        STATUS_PATH => format!(r#"{{"data":{{"v3":["http://{addr}{FEED_PATH}"]}}}}"#).into_bytes(),
        FEED_PATH => FEED_FIXTURE.as_bytes().to_vec(),
        other => panic!("unexpected request for {other}"),
    };
    let answered_gzip = matches!(mode, Mode::GzipWhenAccepted)
        && accept_encoding
            .as_deref()
            .is_some_and(|v| v.contains("gzip"));
    let body = if answered_gzip { gzip(&plain) } else { plain };
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if answered_gzip {
        response.push_str("Content-Encoding: gzip\r\n");
    }
    response.push_str("\r\n");
    stream.write_all(response.as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
    // The client may already have closed its side once it read Content-Length bytes.
    let _ = stream.shutdown().await;

    Seen {
        path,
        accept_encoding,
        answered_gzip,
    }
}

/// What the server saw, once it has answered every request it expected.
async fn finished(server: JoinHandle<Vec<Seen>>) -> Vec<Seen> {
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("the server did not get every request it expected")
        .unwrap()
}

fn paths(seen: &[Seen]) -> Vec<&str> {
    seen.iter().map(|s| s.path.as_str()).collect()
}

/// The shared feed reader, as `vzdv::vatsim::feed` sets it up, reading this server's status file.
fn feed_reader(addr: SocketAddr) -> FeedReader {
    FeedReader::new(
        vzdv::GENERAL_HTTP_CLIENT.clone(),
        format!("http://{addr}{STATUS_PATH}"),
        FeedLimits::default(),
    )
}

/// A reqwest 0.11 client built exactly as vatsim_utils 0.5.5 builds its REST client.
fn vatsim_utils_client() -> reqwest_0_11::Client {
    reqwest_0_11::ClientBuilder::new()
        .user_agent("github.com/celeo/vatsim_utils")
        .build()
        .expect("Invalid HTTP Agent")
}

async fn fetch_with_vatsim_utils_client(url: &str) -> Vec<u8> {
    vatsim_utils_client()
        .get(url)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes()
        .await
        .unwrap()
        .to_vec()
}

fn assert_asked_for_gzip(seen: &[Seen]) {
    for request in seen {
        assert!(
            request.asked_for_gzip(),
            "{} was asked for with Accept-Encoding {:?}",
            request.path,
            request.accept_encoding
        );
    }
}

fn assert_is_fixture(body: &[u8]) {
    assert_eq!(body, FEED_FIXTURE.as_bytes());
    let feed: serde_json::Value = serde_json::from_slice(body).unwrap();
    assert_eq!(feed["pilots"].as_array().unwrap().len(), 2);
    assert_eq!(feed["controllers"][0]["callsign"], "DEN_APP");
}

#[tokio::test]
async fn feed_reader_asks_for_gzip_and_decodes_it() {
    let (addr, server) = serve(Mode::GzipWhenAccepted, 2).await;
    let read = feed_reader(addr).read().await.unwrap();
    let seen = finished(server).await;

    assert_eq!(paths(&seen), [STATUS_PATH, FEED_PATH]);
    assert_asked_for_gzip(&seen);
    for request in &seen {
        assert!(request.answered_gzip, "{} was answered plain", request.path);
    }
    assert!(!read.stale);
    assert_is_fixture(read.snapshot.body());
}

#[tokio::test]
async fn vatsim_utils_client_asks_for_gzip_and_decodes_it() {
    let (addr, server) = serve(Mode::GzipWhenAccepted, 1).await;
    let body = fetch_with_vatsim_utils_client(&format!("http://{addr}{FEED_PATH}")).await;
    let seen = finished(server).await;

    assert_eq!(paths(&seen), [FEED_PATH]);
    assert_asked_for_gzip(&seen);
    assert!(seen[0].answered_gzip, "the server answered plain");
    assert_is_fixture(&body);
}

#[tokio::test]
async fn feed_reader_reads_uncompressed_answers() {
    let (addr, server) = serve(Mode::NeverCompress, 2).await;
    let read = feed_reader(addr).read().await.unwrap();
    let seen = finished(server).await;

    assert_eq!(paths(&seen), [STATUS_PATH, FEED_PATH]);
    assert!(seen.iter().all(|request| !request.answered_gzip));
    assert!(!read.stale);
    assert_is_fixture(read.snapshot.body());
}

#[tokio::test]
async fn vatsim_utils_client_reads_an_uncompressed_answer() {
    let (addr, server) = serve(Mode::NeverCompress, 1).await;
    let body = fetch_with_vatsim_utils_client(&format!("http://{addr}{FEED_PATH}")).await;
    let seen = finished(server).await;

    assert!(!seen[0].answered_gzip);
    assert_is_fixture(&body);
}

//! The HTTP clients that fetch the VATSIM feed ask for gzip and decode it, and still work
//! against a server that never compresses.
//!
//! Two clients are covered: `vzdv::GENERAL_HTTP_CLIENT` (reqwest 0.12), and a reqwest 0.11
//! client built the way vatsim_utils 0.5.5 builds its own (src/live_api.rs, src/rest_api.rs),
//! which is the one every v3 feed call goes through.
//!
//! A local HTTP/1.1 server stands in for the feed. It answers one request, records the
//! `Accept-Encoding` it saw and whether it answered with gzip.

use flate2::{Compression, write::GzEncoder};
use std::io::Write;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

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

/// What the server saw and did.
struct Seen {
    accept_encoding: Option<String>,
    answered_gzip: bool,
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// Start a server that answers one request, and return its URL and a handle to what it saw.
async fn serve_once(mode: Mode) -> (String, JoinHandle<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/v3/vatsim-data.json",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();

        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0, "client closed before sending its request headers");
            request.extend_from_slice(&buf[..n]);
        }
        let head = String::from_utf8(request).unwrap();
        let accept_encoding = head.lines().skip(1).find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("accept-encoding")
                .then(|| value.trim().to_owned())
        });

        let answered_gzip = matches!(mode, Mode::GzipWhenAccepted)
            && accept_encoding
                .as_deref()
                .is_some_and(|v| v.contains("gzip"));
        let body = if answered_gzip {
            gzip(FEED_FIXTURE.as_bytes())
        } else {
            FEED_FIXTURE.as_bytes().to_vec()
        };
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
            accept_encoding,
            answered_gzip,
        }
    });
    (url, server)
}

/// A reqwest 0.11 client built exactly as vatsim_utils 0.5.5 builds its own.
fn vatsim_utils_client() -> reqwest_0_11::Client {
    reqwest_0_11::ClientBuilder::new()
        .user_agent("github.com/celeo/vatsim_utils")
        .build()
        .expect("Invalid HTTP Agent")
}

async fn fetch_with_general_client(url: &str) -> Vec<u8> {
    vzdv::GENERAL_HTTP_CLIENT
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

fn assert_asked_for_gzip(seen: &Seen) {
    assert!(
        seen.accept_encoding
            .as_deref()
            .is_some_and(|v| v.contains("gzip")),
        "Accept-Encoding was {:?}",
        seen.accept_encoding
    );
}

fn assert_is_fixture(body: &[u8]) {
    assert_eq!(body, FEED_FIXTURE.as_bytes());
    let feed: serde_json::Value = serde_json::from_slice(body).unwrap();
    assert_eq!(feed["pilots"].as_array().unwrap().len(), 2);
    assert_eq!(feed["controllers"][0]["callsign"], "DEN_APP");
}

#[tokio::test]
async fn general_client_asks_for_gzip_and_decodes_it() {
    let (url, server) = serve_once(Mode::GzipWhenAccepted).await;
    let body = fetch_with_general_client(&url).await;
    let seen = server.await.unwrap();

    assert_asked_for_gzip(&seen);
    assert!(seen.answered_gzip, "the server did not answer with gzip");
    assert_is_fixture(&body);
}

#[tokio::test]
async fn vatsim_utils_client_asks_for_gzip_and_decodes_it() {
    let (url, server) = serve_once(Mode::GzipWhenAccepted).await;
    let body = fetch_with_vatsim_utils_client(&url).await;
    let seen = server.await.unwrap();

    assert_asked_for_gzip(&seen);
    assert!(seen.answered_gzip, "the server did not answer with gzip");
    assert_is_fixture(&body);
}

#[tokio::test]
async fn general_client_reads_an_uncompressed_answer() {
    let (url, server) = serve_once(Mode::NeverCompress).await;
    let body = fetch_with_general_client(&url).await;
    let seen = server.await.unwrap();

    assert!(!seen.answered_gzip);
    assert_is_fixture(&body);
}

#[tokio::test]
async fn vatsim_utils_client_reads_an_uncompressed_answer() {
    let (url, server) = serve_once(Mode::NeverCompress).await;
    let body = fetch_with_vatsim_utils_client(&url).await;
    let seen = server.await.unwrap();

    assert!(!seen.answered_gzip);
    assert_is_fixture(&body);
}

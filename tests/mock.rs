//! Tests against a mock server, for what can't be reproduced reliably with a real one.

#![cfg(any(feature = "blocking", feature = "async"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Receiver};

use waterfalls_client::{Builder, Error};

/// A request received by the mock server.
struct Request {
    /// Method and path, for example `GET /blocks/tip/hash`.
    target: String,
    /// The lines of the headers, in lowercase.
    headers: Vec<String>,
}

/// Start a server that gives `responses`, status and body, in order.
///
/// Returns a builder for its URL, and the requests it receives.
fn serve(responses: &[(u16, &str)]) -> (Builder, Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let responses: Vec<_> = responses
        .iter()
        .map(|(status, body)| (*status, body.to_string()))
        .collect();
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut lines = reader.by_ref().lines().map(|l| l.unwrap());
            let first = lines.next().unwrap();
            let target = first.rsplit_once(' ').unwrap().0.to_string();
            let headers: Vec<_> = lines
                .take_while(|l| !l.is_empty())
                .map(|l| l.to_lowercase())
                .collect();
            let length = headers
                .iter()
                .find_map(|h| h.strip_prefix("content-length: "))
                .map_or(0, |l| l.parse().unwrap());
            reader.read_exact(&mut vec![0; length]).unwrap();
            // the test may not look at the requests
            let _ = sender.send(Request { target, headers });
            write!(
                stream,
                "HTTP/1.1 {status} x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (Builder::new(&url), receiver)
}

/// A response of the waterfalls endpoint without transactions.
const EMPTY_HISTORY: &str = r#"{"txs_seen":{"addresses":[[]]},"page":0}"#;

fn tx() -> bitcoin::Transaction {
    bitcoin::constants::genesis_block(bitcoin::Network::Regtest)
        .txdata
        .remove(0)
}

fn block_hash() -> bitcoin::BlockHash {
    bitcoin::constants::genesis_block(bitcoin::Network::Regtest).block_hash()
}

fn assert_authorized(requests: Receiver<Request>, expected: &[&str]) {
    for target in expected {
        let request = requests.recv().unwrap();
        assert!(request.target.starts_with(target), "{}", request.target);
        assert!(
            request
                .headers
                .contains(&"authorization: bearer token".to_string()),
            "no authorization in {target}: {:?}",
            request.headers
        );
    }
}

#[cfg(feature = "blocking")]
#[test]
fn headers_are_sent_with_every_request_blocking() {
    let (builder, requests) = serve(&[(200, "text"), (200, EMPTY_HISTORY), (200, "")]);
    let client = builder
        .header("Authorization", "Bearer token")
        .build_blocking();
    client.server_address().unwrap();
    client.waterfalls("descriptor").unwrap();
    client.broadcast(&tx()).unwrap();
    assert_authorized(requests, &["GET /v1", "GET /v4", "POST /tx"]);
}

#[cfg(feature = "async")]
#[tokio::test]
async fn headers_are_sent_with_every_request_async() {
    let (builder, requests) = serve(&[(200, "text"), (200, EMPTY_HISTORY), (200, "")]);
    let client = builder
        .header("Authorization", "Bearer token")
        .build_async()
        .unwrap();
    client.server_address().await.unwrap();
    client.waterfalls("descriptor").await.unwrap();
    client.broadcast(&tx()).await.unwrap();
    assert_authorized(requests, &["GET /v1", "GET /v4", "POST /tx"]);
}

#[cfg(feature = "blocking")]
#[test]
fn header_that_is_not_hex_is_an_error_blocking() {
    let (builder, _requests) = serve(&[(200, "<html>")]);
    let result = builder.build_blocking().get_header_by_hash(&block_hash());
    assert!(matches!(result, Err(Error::HexToBytes(_))), "{result:?}");
}

#[cfg(feature = "async")]
#[tokio::test]
async fn header_that_is_not_hex_is_an_error_async() {
    let (builder, _requests) = serve(&[(200, "<html>")]);
    let client = builder.build_async().unwrap();
    let result = client.get_header_by_hash(&block_hash()).await;
    assert!(matches!(result, Err(Error::HexToBytes(_))), "{result:?}");
}

#[cfg(feature = "blocking")]
#[test]
fn waterfalls_is_retried_blocking() {
    let (builder, requests) = serve(&[(503, "BlockchainChanged"), (200, EMPTY_HISTORY)]);
    let client = builder.max_retries(1).build_blocking();
    client.waterfalls("a/<0;1>/*").unwrap();
    let targets: Vec<_> = requests.iter().map(|r| r.target).collect();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0], targets[1]);

    let (builder, _requests) = serve(&[(503, "first"), (503, "second")]);
    let client = builder.max_retries(1).build_blocking();
    let result = client.waterfalls("descriptor");
    assert!(
        matches!(&result, Err(Error::HttpResponse { status: 503, message }) if message == "second"),
        "{result:?}"
    );
}

#[cfg(feature = "async")]
#[tokio::test]
async fn waterfalls_is_retried_async() {
    let (builder, requests) = serve(&[(503, "BlockchainChanged"), (200, EMPTY_HISTORY)]);
    let client = builder.max_retries(1).build_async().unwrap();
    client.waterfalls("a/<0;1>/*").await.unwrap();
    let targets: Vec<_> = requests.iter().map(|r| r.target).collect();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0], targets[1]);

    let (builder, _requests) = serve(&[(503, "first"), (503, "second")]);
    let client = builder.max_retries(1).build_async().unwrap();
    let result = client.waterfalls("descriptor").await;
    assert!(
        matches!(&result, Err(Error::HttpResponse { status: 503, message }) if message == "second"),
        "{result:?}"
    );
}

/// The outcome of the first attempt may be unknown.
#[cfg(feature = "blocking")]
#[test]
fn broadcast_is_not_retried_blocking() {
    let (builder, requests) = serve(&[(503, ""), (200, "")]);
    let result = builder.build_blocking().broadcast(&tx());
    assert!(matches!(
        result,
        Err(Error::HttpResponse { status: 503, .. })
    ));
    assert!(requests.recv().is_ok());
    assert!(requests.try_recv().is_err());
}

/// The outcome of the first attempt may be unknown.
#[cfg(feature = "async")]
#[tokio::test]
async fn broadcast_is_not_retried_async() {
    let (builder, requests) = serve(&[(503, ""), (200, "")]);
    let result = builder.build_async().unwrap().broadcast(&tx()).await;
    assert!(matches!(
        result,
        Err(Error::HttpResponse { status: 503, .. })
    ));
    assert!(requests.recv().is_ok());
    assert!(requests.try_recv().is_err());
}

#[cfg(feature = "blocking")]
#[test]
fn fee_estimates_blocking() {
    let (builder, requests) = serve(&[(200, r#"{"1":10.5,"1008":1}"#)]);
    let fees = builder.build_blocking().get_fee_estimates().unwrap();
    assert_eq!(fees, [(1, 10.5), (1008, 1.0)].into());
    assert_eq!(requests.recv().unwrap().target, "GET /fee-estimates");
}

#[cfg(feature = "async")]
#[tokio::test]
async fn fee_estimates_async() {
    let (builder, requests) = serve(&[(200, r#"{"1":10.5,"1008":1}"#)]);
    let client = builder.build_async().unwrap();
    let fees = client.get_fee_estimates().await.unwrap();
    assert_eq!(fees, [(1, 10.5), (1008, 1.0)].into());
    assert_eq!(requests.recv().unwrap().target, "GET /fee-estimates");
}

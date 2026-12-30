//! Tests against a mock server, for what can't be reproduced reliably with a real one.

#![cfg(any(feature = "blocking", feature = "async"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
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
    let responses = responses
        .iter()
        .map(|(status, body)| (*status, String::new(), body.as_bytes().to_vec()))
        .collect();
    serve_with_headers(responses)
}

/// Like [`serve`], with also some headers, each ending with a new line, between status and body.
fn serve_with_headers(responses: Vec<(u16, String, Vec<u8>)>) -> (Builder, Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        for (status, headers, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let request = read_request(&mut reader);
            // the test may not look at the requests
            let _ = sender.send(request);
            write!(
                stream,
                "HTTP/1.1 {status} x\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    (Builder::new(&url), receiver)
}

/// Read a request with its body.
fn read_request(reader: &mut BufReader<TcpStream>) -> Request {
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
    Request { target, headers }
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

/// The responses for a confirmed transaction, one in the mempool, an unknown one, and the one of a
/// server without the endpoint.
const TX_STATUSES: &[(u16, &str)] = &[
    (
        200,
        r#"{"confirmed":true,"block_height":102,"block_hash":"0000000000000000000000000000000000000000000000000000000000000001","block_time":7}"#,
    ),
    (200, r#"{"confirmed":false}"#),
    (404, "CannotFindTx"),
    (404, "endpoint not found"),
];

fn tx_status(confirmed: bool) -> waterfalls_client::TxStatus {
    waterfalls_client::TxStatus {
        confirmed,
        block_height: confirmed.then_some(102),
        block_hash: confirmed.then(|| format!("{:064x}", 1).parse().unwrap()),
        block_time: confirmed.then_some(7),
    }
}

#[cfg(feature = "blocking")]
#[test]
fn tx_status_blocking() {
    let (builder, requests) = serve(TX_STATUSES);
    let client = builder.build_blocking();
    let txid = tx().compute_txid();
    let status = client.get_tx_status(&txid).unwrap();
    assert_eq!(status, Some(tx_status(true)));
    let status = client.get_tx_status(&txid).unwrap();
    assert_eq!(status, Some(tx_status(false)));
    assert_eq!(client.get_tx_status(&txid).unwrap(), None);
    let result = client.get_tx_status(&txid);
    assert!(
        matches!(result, Err(Error::HttpResponse { status: 404, .. })),
        "{result:?}"
    );
    let target = requests.recv().unwrap().target;
    assert_eq!(target, format!("GET /tx/{txid}/status"));
}

#[cfg(feature = "async")]
#[tokio::test]
async fn tx_status_async() {
    let (builder, requests) = serve(TX_STATUSES);
    let client = builder.build_async().unwrap();
    let txid = tx().compute_txid();
    let status = client.get_tx_status(&txid).await.unwrap();
    assert_eq!(status, Some(tx_status(true)));
    let status = client.get_tx_status(&txid).await.unwrap();
    assert_eq!(status, Some(tx_status(false)));
    assert_eq!(client.get_tx_status(&txid).await.unwrap(), None);
    let result = client.get_tx_status(&txid).await;
    assert!(
        matches!(result, Err(Error::HttpResponse { status: 404, .. })),
        "{result:?}"
    );
    let target = requests.recv().unwrap().target;
    assert_eq!(target, format!("GET /tx/{txid}/status"));
}

/// The headers with the block of a raw transaction.
const BLOCK_HEADERS: &str = "X-Block-Height: 102\r\nX-Block-Hash: 0000000000000000000000000000000000000000000000000000000000000001\r\nX-Block-Time: 7\r\n";

/// The responses for a transaction with its block, without it, with one of the headers missing or
/// invalid, for an unknown transaction, and an error.
fn raw_txs() -> Vec<(u16, String, Vec<u8>)> {
    let raw = bitcoin::consensus::serialize(&tx());
    let ok = |headers: String| (200, headers, raw.clone());
    vec![
        ok(BLOCK_HEADERS.to_string()),
        ok(String::new()),
        ok(BLOCK_HEADERS.replace("X-Block-Time: 7\r\n", "")),
        ok(BLOCK_HEADERS.replace("102", "-1")),
        (404, String::new(), b"CannotFindTx".to_vec()),
        (400, String::new(), b"InvalidTxid".to_vec()),
    ]
}

#[cfg(feature = "blocking")]
#[test]
fn tx_and_status_blocking() {
    let (builder, requests) = serve_with_headers(raw_txs());
    let client = builder.build_blocking();
    let txid = tx().compute_txid();
    for status in [Some(tx_status(true)), None, None, None] {
        let result = client.get_tx_and_status(&txid).unwrap();
        assert_eq!(result, Some((tx(), status)));
    }
    assert_eq!(client.get_tx_and_status(&txid).unwrap(), None);
    let result = client.get_tx_and_status(&txid);
    assert!(
        matches!(result, Err(Error::HttpResponse { status: 400, .. })),
        "{result:?}"
    );
    let target = requests.recv().unwrap().target;
    assert_eq!(target, format!("GET /tx/{txid}/raw"));
}

#[cfg(feature = "async")]
#[tokio::test]
async fn tx_and_status_async() {
    let (builder, requests) = serve_with_headers(raw_txs());
    let client = builder.build_async().unwrap();
    let txid = tx().compute_txid();
    for status in [Some(tx_status(true)), None, None, None] {
        let result = client.get_tx_and_status(&txid).await.unwrap();
        assert_eq!(result, Some((tx(), status)));
    }
    assert_eq!(client.get_tx_and_status(&txid).await.unwrap(), None);
    let result = client.get_tx_and_status(&txid).await;
    assert!(
        matches!(result, Err(Error::HttpResponse { status: 400, .. })),
        "{result:?}"
    );
    let target = requests.recv().unwrap().target;
    assert_eq!(target, format!("GET /tx/{txid}/raw"));
}

/// The responses for a transaction with a proof, an unknown one, one in the mempool, and the one of
/// a server without the endpoint.
const MERKLE_PROOFS: &[(u16, &str)] = &[
    (
        200,
        r#"{"block_height":102,"merkle":["0000000000000000000000000000000000000000000000000000000000000001"],"pos":1}"#,
    ),
    (404, "CannotFindTx"),
    (404, "TxNotConfirmed"),
    (404, "endpoint not found"),
];

fn merkle_proof() -> waterfalls_client::MerkleProof {
    let sibling = format!("{:064x}", 1).parse().unwrap();
    waterfalls_client::MerkleProof {
        block_height: 102,
        merkle: vec![sibling],
        pos: 1,
    }
}

#[cfg(feature = "blocking")]
#[test]
fn merkle_proof_blocking() {
    let (builder, requests) = serve(MERKLE_PROOFS);
    let client = builder.build_blocking();
    let txid = tx().compute_txid();
    let proof = client.get_merkle_proof(&txid).unwrap();
    assert_eq!(proof, Some(merkle_proof()));
    assert_eq!(client.get_merkle_proof(&txid).unwrap(), None);
    assert_eq!(client.get_merkle_proof(&txid).unwrap(), None);
    let result = client.get_merkle_proof(&txid);
    assert!(
        matches!(result, Err(Error::HttpResponse { status: 404, .. })),
        "{result:?}"
    );
    let target = requests.recv().unwrap().target;
    assert_eq!(target, format!("GET /tx/{txid}/merkle-proof"));
}

#[cfg(feature = "async")]
#[tokio::test]
async fn merkle_proof_async() {
    let (builder, requests) = serve(MERKLE_PROOFS);
    let client = builder.build_async().unwrap();
    let txid = tx().compute_txid();
    let proof = client.get_merkle_proof(&txid).await.unwrap();
    assert_eq!(proof, Some(merkle_proof()));
    assert_eq!(client.get_merkle_proof(&txid).await.unwrap(), None);
    assert_eq!(client.get_merkle_proof(&txid).await.unwrap(), None);
    let result = client.get_merkle_proof(&txid).await;
    assert!(
        matches!(result, Err(Error::HttpResponse { status: 404, .. })),
        "{result:?}"
    );
    let target = requests.recv().unwrap().target;
    assert_eq!(target, format!("GET /tx/{txid}/merkle-proof"));
}

/// Like [`serve`], but all the responses are given on the first connection.
///
/// Another connection isn't accepted: a request using it times out.
fn serve_on_one_connection(responses: &'static [(u16, &str)]) -> Builder {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        answer(&mut stream, responses);
        // keep listening, for the other connections to time out
        std::thread::park();
        drop(listener);
    });
    Builder::new(&url).timeout(5)
}

/// Give `responses` to the requests on `stream`, leaving it open.
fn answer(stream: &mut TcpStream, responses: &[(u16, &str)]) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    for (status, body) in responses {
        read_request(&mut reader);
        let head = format!(
            "HTTP/1.1 {status} x\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        // the body arrives later, a client not waiting for it can't reuse the connection
        std::thread::sleep(std::time::Duration::from_millis(50));
        stream.write_all(body.as_bytes()).unwrap();
    }
}

/// A retry, an error and a POST among them.
const ON_ONE_CONNECTION: &[(u16, &str)] = &[
    (503, "BlockchainChanged"),
    (200, EMPTY_HISTORY),
    (404, "CannotFindTx"),
    (200, "txid"),
    (400, "InvalidTx"),
    (200, "address"),
];

#[cfg(feature = "blocking")]
#[test]
fn connection_is_reused_blocking() {
    let client = serve_on_one_connection(ON_ONE_CONNECTION).build_blocking();
    client.waterfalls("descriptor").unwrap();
    assert!(client.get_tx(&tx().compute_txid()).unwrap().is_none());
    client.broadcast(&tx()).unwrap();
    client.broadcast(&tx()).unwrap_err();
    assert_eq!(client.clone().server_address().unwrap(), "address");
}

#[cfg(feature = "async")]
#[tokio::test]
async fn connection_is_reused_async() {
    let client = serve_on_one_connection(ON_ONE_CONNECTION)
        .build_async()
        .unwrap();
    client.waterfalls("descriptor").await.unwrap();
    assert!(client.get_tx(&tx().compute_txid()).await.unwrap().is_none());
    client.broadcast(&tx()).await.unwrap();
    client.broadcast(&tx()).await.unwrap_err();
    assert_eq!(client.clone().server_address().await.unwrap(), "address");
}

/// The server closes a connection after its response, without saying it.
#[cfg(feature = "blocking")]
#[test]
fn closed_connection_is_not_reused_blocking() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sender, closed) = channel();
    std::thread::spawn(move || {
        for _ in 0..2 {
            answer(&mut listener.accept().unwrap().0, &[(200, "address")]);
            sender.send(()).unwrap();
        }
    });
    let client = Builder::new(&url).timeout(5).build_blocking();
    for _ in 0..2 {
        assert_eq!(client.server_address().unwrap(), "address");
        closed.recv().unwrap();
    }
}

/// More than the 10 MB that `ureq` reads by default.
#[cfg(feature = "blocking")]
#[test]
fn big_response_blocking() {
    let body = "a".repeat(11 << 20);
    let (builder, _requests) = serve(&[(200, &body)]);
    let text = builder.build_blocking().server_address().unwrap();
    assert_eq!(text.len(), body.len());
}

/// Start a SOCKS5 proxy for one connection, that answers itself as the server.
///
/// Returns its address, and the name of the server it's asked for.
#[cfg(any(
    feature = "blocking",
    feature = "async-https",
    feature = "async-https-native",
    feature = "async-https-rustls"
))]
fn serve_socks() -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let read = |n: usize| {
            let mut bytes = vec![0; n];
            (&stream).read_exact(&mut bytes).unwrap();
            bytes
        };
        // version and authentication methods
        let methods = read(2)[1];
        read(methods.into());
        (&stream).write_all(&[5, 0]).unwrap();
        // version, connect, reserved, 3 for a name, length of the name
        let head = read(5);
        assert_eq!(head[..4], [5, 1, 0, 3]);
        let name = read(head[4].into());
        read(2); // port
        sender.send(String::from_utf8(name).unwrap()).unwrap();
        (&stream)
            .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
            .unwrap();
        answer(&mut stream, &[(200, "address")]);
    });
    (format!("socks5h://{address}"), receiver)
}

#[cfg(feature = "blocking")]
#[test]
fn socks_proxy_resolves_the_name_blocking() {
    let (proxy, name) = serve_socks();
    let builder = Builder::new("http://example.onion").proxy(&proxy);
    let client = builder.timeout(5).build_blocking();
    assert_eq!(client.server_address().unwrap(), "address");
    assert_eq!(name.recv().unwrap(), "example.onion");
}

// `reqwest` without TLS refuses the scheme of the proxy
#[cfg(any(
    feature = "async-https",
    feature = "async-https-native",
    feature = "async-https-rustls"
))]
#[tokio::test]
async fn socks_proxy_resolves_the_name_async() {
    let (proxy, name) = serve_socks();
    let builder = Builder::new("http://example.onion").proxy(&proxy);
    let client = builder.timeout(5).build_async().unwrap();
    assert_eq!(client.server_address().await.unwrap(), "address");
    assert_eq!(name.recv().unwrap(), "example.onion");
}

/// Following it with a GET would give a success, without a broadcast.
#[cfg(feature = "blocking")]
#[test]
fn broadcast_does_not_follow_redirects_blocking() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for head in ["302 x\r\nLocation: /login", "200 x"] {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut BufReader::new(stream.try_clone().unwrap()));
            let response =
                format!("HTTP/1.1 {head}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    let client = Builder::new(&url).timeout(5).build_blocking();
    match client.broadcast(&tx()) {
        Err(Error::HttpResponse { status, .. }) => assert_eq!(status, 302),
        result => panic!("unexpected {result:?}"),
    }
}

/// The fields are public: changing them after building the client has an effect.
#[cfg(feature = "blocking")]
#[test]
fn timeout_can_be_changed_blocking() {
    // it accepts connections, without answering
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mut client = Builder::new(&url).timeout(60).build_blocking();
    client.timeout = Some(1);
    let start = std::time::Instant::now();
    client.server_address().unwrap_err();
    assert!(start.elapsed().as_secs() < 30);
}

/// Run by [`env_proxy_depends_on_the_scheme_blocking`], in a process with its own environment.
#[cfg(feature = "blocking")]
#[test]
fn env_proxy_child() {
    let Ok(url) = std::env::var("TEST_URL") else {
        return; // not run by that test
    };
    let client = Builder::new(&url).timeout(5).build_blocking();
    assert_eq!(client.server_address().unwrap(), "address");
}

#[cfg(feature = "blocking")]
#[test]
fn env_proxy_depends_on_the_scheme_blocking() {
    // nothing listens there
    let dead = "http://127.0.0.1:1";
    let get = |url: &str, vars: &[(&str, &str)]| {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        for name in ["http_proxy", "https_proxy", "all_proxy", "no_proxy"] {
            command.env_remove(name).env_remove(name.to_uppercase());
        }
        command
            .args(["--exact", "env_proxy_child"])
            .env("TEST_URL", url)
            .envs(vars.iter().copied());
        command.output().unwrap().status.success()
    };
    let server = || {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            answer(&mut listener.accept().unwrap().0, &[(200, "address")]);
        });
        url
    };
    assert!(get(&server(), &[("HTTPS_PROXY", dead)]));
    assert!(!get(&server(), &[("http_proxy", dead)]));
    assert!(!get(&server(), &[("ALL_PROXY", dead)]));
    assert!(get(
        &server(),
        &[("http_proxy", dead), ("NO_PROXY", "127.0.0.1")]
    ));
    // the proxy is the one answering
    assert!(get("http://server.invalid", &[("http_proxy", &server())]));
}

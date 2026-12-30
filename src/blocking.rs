// Bitcoin Dev Kit
// Written in 2020 by Alekos Filini <alekos.filini@gmail.com>
//
// Copyright (c) 2020-2021 Bitcoin Dev Kit Developers
//
// This file is licensed under the Apache License, Version 2.0 <LICENSE-APACHE
// or http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your option.
// You may not use this file except in accordance with one or both of these
// licenses.

//! Waterfalls by way of `ureq` HTTP client.

use std::collections::HashMap;
use std::str::FromStr;
use std::thread;
use std::time::Duration;

#[allow(unused_imports)]
use log::{debug, error, info, trace};

use ureq::config::RedirectAuthHeaders;
use ureq::http::{HeaderMap, Response};
use ureq::typestate::WithoutBody;
use ureq::{Agent, Proxy, RequestBuilder};

use bitcoin::consensus::{deserialize, serialize, Decodable};
use bitcoin::hex::{DisplayHex, FromHex};
use bitcoin::Address;
use bitcoin::{block::Header as BlockHeader, BlockHash, Transaction, Txid};

use crate::{
    Builder, Error, MerkleProof, TxStatus, WaterfallResponse, BASE_BACKOFF_MILLIS,
    RETRYABLE_ERROR_CODES,
};

/// How many connections are kept open for the next requests.
const MAX_IDLE_CONNECTIONS: usize = 10;

/// How long an unused connection is kept. It's less than the 10 seconds after which the server
/// closes it, not to send a request on a connection that is being closed.
const MAX_IDLE_AGE: Duration = Duration::from_secs(5);

/// A blocking client.
///
/// It keeps the connections to the server open and uses them again, also from many threads: create
/// one client and share it. Its clones use the same connections.
#[derive(Debug, Clone)]
pub struct BlockingClient {
    /// The URL of the Waterfalls server.
    url: String,
    /// The proxy is ignored when targeting `wasm32`.
    pub proxy: Option<String>,
    /// Socket timeout.
    pub timeout: Option<u64>,
    /// HTTP headers to set on every request made to Waterfalls server
    pub headers: HashMap<String, String>,
    /// Number of times to retry a request
    pub max_retries: usize,
    /// The HTTP client, with the open connections.
    agent: Agent,
}

impl BlockingClient {
    /// Build a blocking client from a [`Builder`]
    pub fn from_builder(builder: Builder) -> Self {
        let agent = agent(&builder);
        Self {
            url: builder.base_url,
            proxy: builder.proxy,
            timeout: builder.timeout,
            headers: builder.headers,
            max_retries: builder.max_retries,
            agent,
        }
    }

    /// Get the underlying base URL.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Prepare a raw HTTP GET request with the given URI `path`.
    pub fn get_request(&self, path: &str) -> Result<RequestBuilder<WithoutBody>, Error> {
        self.configure(self.agent.get(format!("{}{}", self.url, path)))
    }

    /// Apply the proxy, the timeout and the headers of this client to `request`.
    fn configure<B>(&self, mut request: RequestBuilder<B>) -> Result<RequestBuilder<B>, Error> {
        if let Some(proxy) = &self.proxy {
            let proxy = Proxy::new(proxy)?;
            request = request.config().proxy(Some(proxy)).build();
        }

        // Only if it was changed after building the client: `ureq` prepares the TLS configuration
        // again, for each connection, when a request has its own settings
        let timeout = self.timeout.map(Duration::from_secs);
        if self.agent.config().timeouts().global != timeout {
            request = request.config().timeout_global(timeout).build();
        }

        for (key, value) in &self.headers {
            request = request.header(key, value);
        }

        Ok(request)
    }

    fn get_opt_response<T: Decodable>(&self, path: &str) -> Result<Option<T>, Error> {
        match self.get_with_retry(path) {
            Ok(body) => Ok(Some(deserialize::<T>(&body)?)),
            Err(Error::HttpResponse { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn get_response_hex<T: Decodable>(&self, path: &str) -> Result<T, Error> {
        let hex_str = self.get_response_str(path)?;
        Ok(deserialize::<T>(&Vec::from_hex(&hex_str)?)?)
    }

    fn get_response_json_with_query<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query_params: &[(&str, &str)],
    ) -> Result<T, Error> {
        let mut path_and_query = path.to_string();
        for (i, (key, value)) in query_params.iter().enumerate() {
            path_and_query.push(if i == 0 { '?' } else { '&' });
            // URL encode the key and value to handle special characters
            let encoded_key = urlencoding::encode(key);
            let encoded_value = urlencoding::encode(value);
            path_and_query.push_str(&format!("{encoded_key}={encoded_value}"));
        }

        Ok(serde_json::from_slice(
            &self.get_with_retry(&path_and_query)?,
        )?)
    }

    fn get_response_str(&self, path: &str) -> Result<String, Error> {
        Ok(String::from_utf8_lossy(&self.get_with_retry(path)?).into_owned())
    }

    /// Get a [`Transaction`] option given its [`Txid`]
    pub fn get_tx(&self, txid: &Txid) -> Result<Option<Transaction>, Error> {
        self.get_opt_response(&format!("/tx/{txid}/raw"))
    }

    /// Get a [`Transaction`] given its [`Txid`].
    pub fn get_tx_no_opt(&self, txid: &Txid) -> Result<Transaction, Error> {
        match self.get_tx(txid) {
            Ok(Some(tx)) => Ok(tx),
            Ok(None) => Err(Error::TransactionNotFound(*txid)),
            Err(e) => Err(e),
        }
    }

    /// Get a [`Transaction`] given its [`Txid`], with its [`TxStatus`] if the server returns it
    ///
    /// It's a single request, while [`get_tx`](Self::get_tx) and
    /// [`get_tx_status`](Self::get_tx_status) are two. It's `None` if the server doesn't find the
    /// transaction.
    ///
    /// The server returns the block only when it's too deep to be reorged out, so a status is always
    /// a confirmed one. Without it the transaction may still be confirmed: ask
    /// [`get_tx_status`](Self::get_tx_status). It's always missing with version 0.12 of the server,
    /// or older.
    pub fn get_tx_and_status(
        &self,
        txid: &Txid,
    ) -> Result<Option<(Transaction, Option<TxStatus>)>, Error> {
        match self.get_with_retry_and_headers(&format!("/tx/{txid}/raw")) {
            Ok((headers, body)) => {
                let status = TxStatus::from_headers(|name| headers.get(name)?.to_str().ok());
                Ok(Some((deserialize(&body)?, status)))
            }
            Err(Error::HttpResponse { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Get the [`TxStatus`] of a transaction given its [`Txid`]: whether it's confirmed, and where
    ///
    /// It's `None` if the transaction is neither in the chain nor in the mempool. A transaction is
    /// found right after its broadcast, while the waterfalls endpoints may return it later. One in
    /// a block that the server has not indexed yet is unconfirmed.
    ///
    /// It needs version 0.12 of the server, or later: the older ones don't have this endpoint,
    /// which results in an [`Error::HttpResponse`] with status 404.
    pub fn get_tx_status(&self, txid: &Txid) -> Result<Option<TxStatus>, Error> {
        let path = format!("/tx/{txid}/status");
        match self.get_response_json_with_query(&path, &[]) {
            Ok(status) => Ok(Some(status)),
            Err(e) if e.is_tx_not_found() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Get the [`MerkleProof`] of a transaction given its [`Txid`], to verify that it's in a block
    ///
    /// It's `None` if the server doesn't know the transaction, or if it isn't confirmed. A reorg
    /// changes the proof.
    ///
    /// It needs version 0.12 of the server, or later: the older ones don't have this endpoint,
    /// which results in an [`Error::HttpResponse`] with status 404.
    pub fn get_merkle_proof(&self, txid: &Txid) -> Result<Option<MerkleProof>, Error> {
        let path = format!("/tx/{txid}/merkle-proof");
        match self.get_response_json_with_query(&path, &[]) {
            Ok(proof) => Ok(Some(proof)),
            Err(e) if e.is_merkle_proof_not_found() => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Query the waterfalls endpoint with a descriptor
    pub fn waterfalls(&self, descriptor: &str) -> Result<WaterfallResponse, Error> {
        let path = "/v4/waterfalls";
        self.get_response_json_with_query(path, &[("descriptor", descriptor)])
    }

    /// Query the waterfalls endpoint with addresses
    ///
    /// The histories are in the order of `addresses`, under the key `addresses`. The ones listed in
    /// [`WaterfallResponse::has_more`] are truncated, see
    /// [`waterfalls_address_page`](Self::waterfalls_address_page) for the rest.
    pub fn waterfalls_addresses(&self, addresses: &[Address]) -> Result<WaterfallResponse, Error> {
        let addresses_str = addresses
            .iter()
            .map(|a| a.to_string())
            .collect::<Vec<String>>()
            .join(",");
        let path = "/v4/waterfalls";
        self.get_response_json_with_query(path, &[("addresses", &addresses_str)])
    }

    /// Query the waterfalls endpoint with an address, for a `page` of its history starting from 0
    ///
    /// The address is in [`WaterfallResponse::has_more`] if there is another page. The server
    /// supports pages after the first for a single address only.
    ///
    /// The chain can change between the requests of two pages: compare
    /// [`WaterfallResponse::tip_meta`] with the one of the first page, and start again from it if
    /// they are different.
    pub fn waterfalls_address_page(
        &self,
        address: &Address,
        page: u16,
    ) -> Result<WaterfallResponse, Error> {
        self.get_response_json_with_query(
            "/v4/waterfalls",
            &[
                ("addresses", &address.to_string()),
                ("page", &page.to_string()),
            ],
        )
    }

    /// Query waterfalls with version-specific parameters
    pub fn waterfalls_version(
        &self,
        descriptor: &str,
        version: u8,
        page: Option<u32>,
        to_index: Option<u32>,
        utxo_only: bool,
    ) -> Result<WaterfallResponse, Error> {
        let path = format!("/v{version}/waterfalls");
        let mut query_params = vec![
            ("descriptor", descriptor.to_string()),
            ("utxo_only", utxo_only.to_string()),
        ];

        if let Some(page) = page {
            query_params.push(("page", page.to_string()));
        }
        if let Some(to_index) = to_index {
            query_params.push(("to_index", to_index.to_string()));
        }

        let query_refs: Vec<(&str, &str)> =
            query_params.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.get_response_json_with_query(&path, &query_refs)
    }

    /// Get a [`BlockHeader`] given a particular block hash.
    pub fn get_header_by_hash(&self, block_hash: &BlockHash) -> Result<BlockHeader, Error> {
        self.get_response_hex(&format!("/block/{block_hash}/header"))
    }

    /// Get the server's public key for encryption
    pub fn server_recipient(&self) -> Result<String, Error> {
        self.get_response_str("/v1/server_recipient")
    }

    /// Get the server's address for message signing verification
    pub fn server_address(&self) -> Result<String, Error> {
        self.get_response_str("/v1/server_address")
    }

    /// Get time since last block with freshness indicator
    pub fn time_since_last_block(&self) -> Result<String, Error> {
        self.get_response_str("/v1/time_since_last_block")
    }

    /// Broadcast a [`Transaction`] to Waterfalls
    pub fn broadcast(&self, transaction: &Transaction) -> Result<(), Error> {
        let request = self.configure(self.agent.post(format!("{}/tx", self.url)))?;
        // A redirect would turn the POST into a GET, whose success says nothing on the transaction
        let request = request.config().max_redirects(0).build();
        let response = request.send(serialize(transaction).to_lower_hex_string())?;
        read_body(response).map(|_| ())
    }

    /// Get the [`BlockHash`] of the current blockchain tip.
    pub fn get_tip_hash(&self) -> Result<BlockHash, Error> {
        self.get_response_str("/blocks/tip/hash")
            .map(|s| BlockHash::from_str(s.as_str()).map_err(Error::HexToArray))?
    }

    /// Get the [`BlockHash`] of a specific block height
    pub fn get_block_hash(&self, block_height: u32) -> Result<BlockHash, Error> {
        self.get_response_str(&format!("/block-height/{block_height}"))
            .map(|s| BlockHash::from_str(s.as_str()).map_err(Error::HexToArray))?
    }

    /// Get the fee estimates of the node, in sat/vB, by confirmation target in blocks
    ///
    /// The targets the node has no estimate for are missing.
    pub fn get_fee_estimates(&self) -> Result<HashMap<u16, f64>, Error> {
        self.get_response_json_with_query("/fee-estimates", &[])
    }

    /// Get the JSON with the transaction history of an address, in a format similar to Esplora
    ///
    /// Each entry has only the `txid`, and a `status` with `block_height`, -1 in the mempool, and
    /// `block_hash`. The history is truncated without notice: use
    /// [`waterfalls_addresses`](Self::waterfalls_addresses) to have it complete.
    pub fn get_address_txs(&self, address: &Address) -> Result<String, Error> {
        let path = format!("/address/{address}/txs");
        self.get_response_str(&path)
    }

    /// Sends a GET request to the given `path`, retrying failed attempts
    /// for retryable error codes until max retries hit.
    fn get_with_retry(&self, path: &str) -> Result<Vec<u8>, Error> {
        self.get_with_retry_and_headers(path).map(|(_, body)| body)
    }

    /// Like [`get_with_retry`](Self::get_with_retry), with also the headers of the response.
    fn get_with_retry_and_headers(&self, path: &str) -> Result<(HeaderMap, Vec<u8>), Error> {
        let mut delay = BASE_BACKOFF_MILLIS;
        let mut attempts = 0;

        loop {
            match read_body(self.get_request(path)?.call()?) {
                Err(Error::HttpResponse { status, .. })
                    if attempts < self.max_retries && RETRYABLE_ERROR_CODES.contains(&status) =>
                {
                    thread::sleep(delay);
                    attempts += 1;
                    delay *= 2;
                }
                result => return result,
            }
        }
    }
}

/// The headers and the body of `response`, or an error if its status isn't 200.
///
/// The body is read in both cases, otherwise the connection can't be used again.
fn read_body(response: Response<ureq::Body>) -> Result<(HeaderMap, Vec<u8>), Error> {
    let (parts, mut body) = response.into_parts();
    let status = parts.status.as_u16();
    // `with_config` for no limit on the size, which is 10 MB without it
    let body = body.with_config().read_to_vec()?;
    if status == 200 {
        Ok((parts.headers, body))
    } else {
        let message = String::from_utf8_lossy(&body).into_owned();
        Err(Error::HttpResponse { status, message })
    }
}

/// The proxy set in the environment for the scheme of `url`.
///
/// The default of `ureq` doesn't look at the scheme: it would use `HTTPS_PROXY` for `http` too.
fn env_proxy(url: &str) -> Option<Proxy> {
    // It's the only way to have `NO_PROXY` evaluated
    if Proxy::try_from_env()?.is_no_proxy(&url.parse().ok()?) {
        return None;
    }
    // `HTTP_PROXY` is missing on purpose, a CGI script gets it from the header `Proxy` of a request
    let names: &[&str] = if url.starts_with("https:") {
        &["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]
    } else {
        &["http_proxy", "all_proxy", "ALL_PROXY"]
    };
    let value = names.iter().find_map(|name| std::env::var(name).ok())?;
    Proxy::new(&value).ok()
}

fn agent(builder: &Builder) -> Agent {
    let config = Agent::config_builder()
        .proxy(env_proxy(&builder.base_url))
        .timeout_global(builder.timeout.map(Duration::from_secs))
        .http_status_as_error(false)
        .redirect_auth_headers(RedirectAuthHeaders::SameHost)
        .max_idle_connections(MAX_IDLE_CONNECTIONS)
        .max_idle_connections_per_host(MAX_IDLE_CONNECTIONS)
        .max_idle_age(MAX_IDLE_AGE);

    // `ureq` uses `rustls` unless told otherwise, even if only the other one is enabled
    #[cfg(all(
        feature = "blocking-https-native",
        not(feature = "blocking-https-rustls")
    ))]
    let config = config.tls_config(
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    );

    config.build().new_agent()
}

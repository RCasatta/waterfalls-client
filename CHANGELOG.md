# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The tags up to `v0.9.0` are releases of `esplora-client`, which this crate is a fork of.

## [Unreleased]

## [0.3.2] - 2026-12-30

### Added

- `get_tx_and_status`, for a transaction and its block in a single request. The server returns the
  block only when it's too deep to be reorged out, and only in versions after 0.12: without it, ask
  `get_tx_status`.

## [0.3.1] - 2026-12-29

### Added

- `get_tx_status`, for whether a transaction is confirmed and in which block. It needs
  version 0.12 of the server, or later.
- `get_merkle_proof`, for the proof of inclusion of a transaction in its block, and the type
  `MerkleProof`. It needs version 0.12 of the server, or later.

## [0.3.0] - 2026-12-28

### Fixed

- **The output index in `V::Vout` was one more than the real one.** `V::from_raw(1)` is now `V::Vout(0)`,
  as in the server, it was `V::Vout(1)`. Remove any correction for it in your code. `V::Vin` was right.
- `BlockingClient::broadcast` sends the configured headers. They were in all the other requests, so
  with an `Authorization` header only the broadcast failed.
- `BlockingClient::get_header_by_hash` returns an error if the response isn't hex, it panicked.
- The requests to the waterfalls endpoint are retried like the other GET requests. The server answers
  503 while it indexes a block.

### Added

- The blocking client reuses its connections, as the async one did. Many requests in a row are much
  faster, in particular with TLS. Create one client and share it, or its clones.
- The blocking client supports SOCKS proxies. It was documented, but only HTTP ones worked.
- `WaterfallResponse::has_more`, the addresses with a truncated history. Code that builds a
  `WaterfallResponse` must set it.
- `waterfalls_address_page`, for the pages of the history of an address.
- `get_fee_estimates`.
- `Error` implements `source`, and `Display` with a message instead of the `Debug` form.

### Changed

- The blocking client uses `ureq` instead of `minreq`, which can't reuse connections.
  - `BlockingClient::get_request` returns a `ureq::RequestBuilder`, to send with `call`.
  - `Error::Minreq` is replaced by `Error::Ureq`, and by `Error::Json` for invalid JSON.
  - `blocking-https` and `blocking-https-rustls` use `aws-lc`, which needs a C compiler to build.
  - The default port of an HTTP proxy is 80.
  - The environment variable `MINREQ_TIMEOUT` has no effect, and `NO_PROXY` is respected.
  - `BlockingClient::broadcast` doesn't follow redirects, it returns them as an `Error::HttpResponse`.
- `reqwest` is updated from 0.12 to 0.13. It is in the API, in `AsyncClient::client`, `AsyncClient::from_client`
  and `Error::Reqwest`.
  - `async-https`, which is a default feature, uses `rustls` instead of the TLS library of the platform.
    Use `async-https-native` for the latter.
  - `rustls` takes the root certificates from the platform, and uses `aws-lc`, which needs a C compiler
    to build.
- The minimum Rust version is 1.88.0. The declared one was 1.63.0, but it wasn't checked.
- `Error` is `#[non_exhaustive]`.

### Removed

- The feature `async-https-rustls-manual-roots`. `Builder` can't set the certificates, so it was useful
  only with `AsyncClient::from_client`: enable the features of `reqwest` you need in your crate instead.
- The types coming from Esplora that no method returned: `PrevOut`, `Vin`, `Vout`, `MerkleProof`,
  `OutputStatus`, `BlockStatus`, `Tx`, `BlockTime`, `BlockSummary`, `AddressStats` and `AddressTxsSummary`.
- `Error::StatusCode`, for a failure that can't happen anymore.
- `Error::HeaderHeightNotFound`, `Error::HeaderHashNotFound` and `Error::InvalidResponse`, which were
  never returned.

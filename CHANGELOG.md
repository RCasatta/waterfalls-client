# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The tags up to `v0.9.0` are releases of `esplora-client`, which this crate is a fork of.

## [Unreleased]

### Fixed

- **The output index in `V::Vout` was one more than the real one.** `V::from_raw(1)` is now `V::Vout(0)`,
  as in the server, it was `V::Vout(1)`. Remove any correction for it in your code. `V::Vin` was right.
- `BlockingClient::broadcast` sends the configured headers. They were in all the other requests, so
  with an `Authorization` header only the broadcast failed.
- `BlockingClient::get_header_by_hash` returns an error if the response isn't hex, it panicked.
- The requests to the waterfalls endpoint are retried like the other GET requests. The server answers
  503 while it indexes a block.

### Added

- `WaterfallResponse::has_more`, the addresses with a truncated history. Code that builds a
  `WaterfallResponse` must set it.
- `waterfalls_address_page`, for the pages of the history of an address.
- `get_fee_estimates`.
- `Error` implements `source`, and `Display` with a message instead of the `Debug` form.

### Changed

- The minimum Rust version is 1.88.0. The declared one was 1.63.0, but it wasn't checked.
- `Error` is `#[non_exhaustive]`.

### Removed

- The feature `async-https-rustls-manual-roots`. `Builder` can't set the certificates, so it was useful
  only with `AsyncClient::from_client`: enable the features of `reqwest` you need in your crate instead.
- The types coming from Esplora that no method returned: `PrevOut`, `Vin`, `Vout`, `MerkleProof`,
  `OutputStatus`, `BlockStatus`, `Tx`, `BlockTime`, `BlockSummary`, `AddressStats` and `AddressTxsSummary`.
- `Error::HeaderHeightNotFound`, `Error::HeaderHashNotFound` and `Error::InvalidResponse`, which were
  never returned.

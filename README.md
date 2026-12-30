# waterfalls-client

Client library for the [Waterfalls](https://github.com/RCasatta/waterfalls) API, blocking or async, with
support for TLS and SOCKS proxies.

A Waterfalls server returns the history of all the scripts of a descriptor, or of many addresses, in a
single response. It has also some of the endpoints of Esplora: transactions, their status and merkle
proofs, block headers, fee estimates and broadcast.

The library is tested with version 0.12 of the server. The older ones don't have the endpoints of
`get_tx_status` and `get_merkle_proof`. `get_tx_and_status` works with all of them, but the status is
returned only by the versions after 0.12.

## Usage

### Blocking

```rust,no_run
use waterfalls_client::Builder;

# fn main() -> Result<(), waterfalls_client::Error> {
let client = Builder::new("http://localhost:3102").build_blocking();

let response = client.waterfalls("wpkh(tpub.../<0;1>/*)")?;
for (descriptor, histories) in &response.txs_seen {
    for (index, history) in histories.iter().enumerate() {
        for tx_seen in history {
            println!("{descriptor} {index}: {} at {}", tx_seen.txid, tx_seen.height);
        }
    }
}
# Ok(())
# }
```

### Async

```rust,no_run
use waterfalls_client::Builder;

# async fn example() -> Result<(), waterfalls_client::Error> {
let url = "https://waterfalls.liquidwebwallet.org/bitcoinsignet/api";
let client = Builder::new(url).build_async()?;

let tip = client.get_tip_hash().await?;
let header = client.get_header_by_hash(&tip).await?;
let fees = client.get_fee_estimates().await?;
# Ok(())
# }
```

### Long histories

The server returns a limited number of transactions for each script, 25 by default. `has_more` lists the
addresses with more, to ask for page by page. The chain can change between two pages, in this case start
again from the first one:

```rust,no_run
use bitcoin::Address;
use waterfalls_client::{BlockingClient, Error, TxSeen};

/// The history of `address`, or `None` if the chain changed while reading it.
fn history(client: &BlockingClient, address: &Address) -> Result<Option<Vec<TxSeen>>, Error> {
    let mut history = vec![];
    let mut tip = None;
    for page in 0.. {
        let response = client.waterfalls_address_page(address, page)?;
        if page > 0 && response.tip_meta != tip {
            return Ok(None);
        }
        tip = response.tip_meta;
        history.extend(response.txs_seen.into_values().flatten().flatten());
        if response.has_more.is_none_or(|addresses| addresses.is_empty()) {
            break;
        }
    }
    Ok(Some(history))
}
```

### Connections

Both clients keep the connections open and use them again, which makes many requests in a row much faster:
create one client and share it. Clones use the same connections.

### Retries

GET requests are sent again when the server answers 429, 500 or 503, up to `Builder::max_retries` times.
Broadcasting is never retried, since the outcome of the first attempt may be unknown.

## Features

The default ones are `blocking`, `async`, `async-https` and `tokio`. Note that the blocking client has no TLS
by default.

- `blocking`: the blocking client, with [ureq](https://docs.rs/ureq) and support for proxies
  - `blocking-https`: with TLS, using the default backend, which is `rustls`
  - `blocking-https-rustls`: with TLS, using `rustls` and the root certificates of Mozilla
  - `blocking-https-native`: with TLS, using the library and the root certificates of the platform, if
    `rustls` isn't enabled too
  - `blocking-https-bundled`: like `blocking-https-native`, with a bundled OpenSSL where it's used
- `async`: the async client, with [reqwest](https://docs.rs/reqwest) and support for proxies. SOCKS ones
  work only if TLS is enabled too, for a limit of `reqwest`
  - `async-https`: with TLS, using the default backend of `reqwest`
  - `async-https-native`: with TLS, using the library of the platform
  - `async-https-rustls`: with TLS, using `rustls`, if `async-https-native` isn't enabled too

The minimum Rust version is 1.88.0.

## Development

`nix develop`, or direnv, provides the toolchain and the `bitcoind` used by the integration tests. Without
nix, set `BITCOIND_EXEC` to the path of the executable.

```bash
cargo test
cargo test --all-features -- --ignored    # uses public servers
```

pub use bitcoin::consensus::{deserialize, serialize};
pub use bitcoin::hex::FromHex;
pub use bitcoin::{
    transaction, Amount, BlockHash, OutPoint, ScriptBuf, Transaction, TxIn, TxOut, Txid, Witness,
};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Response from the waterfalls endpoint
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub struct WaterfallResponse {
    pub txs_seen: BTreeMap<String, Vec<Vec<TxSeen>>>,
    pub page: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip: Option<BlockHash>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub tip_meta: Option<BlockMeta>,

    /// The addresses whose history is truncated in this response.
    ///
    /// The server returns a limited number of transactions for each script, 25 by default. The
    /// rest of the history of an address is in the following pages of a request for that
    /// address only.
    ///
    /// In the response for a descriptor, the scripts without an address are in the form
    /// `non_address_script:<derivation_index>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_more: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone, Ord, PartialOrd)]
pub struct BlockMeta {
    /// The block hash
    pub b: BlockHash,

    /// The block timestamp
    pub t: u32,

    /// The block height
    pub h: u32,
}

/// A transaction seen in the blockchain for a specific script
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct TxSeen {
    pub txid: Txid,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_hash: Option<BlockHash>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_timestamp: Option<u32>,
    #[serde(skip_serializing_if = "V::is_undefined", default)]
    pub v: V,
}

/// Enum representing whether a transaction was seen in a vout or vin
///
/// The indexes are the ones in the transaction, starting from 0. In the responses of the server
/// this is a number:
/// - 0 is `Undefined`
/// - `n > 0` is the output `n - 1`
/// - `n < 0` is the input `-n - 1`
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum V {
    #[default]
    Undefined,
    Vin(u32),
    Vout(u32),
}

impl V {
    pub fn is_undefined(&self) -> bool {
        matches!(self, V::Undefined)
    }

    /// The number used by the server for this value
    pub fn raw(&self) -> i32 {
        match self {
            V::Undefined => 0,
            V::Vout(n) => (*n + 1) as i32,
            V::Vin(n) => -(*n as i32) - 1,
        }
    }

    /// Convert from the number used by the server
    pub fn from_raw(raw: i32) -> Self {
        match raw {
            0 => V::Undefined,
            x if x > 0 => V::Vout((x - 1) as u32),
            // `-x - 1`, which would overflow with `i32::MIN`
            x => V::Vin(!x as u32),
        }
    }
}

impl Serialize for V {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_i32(self.raw())
    }
}

impl<'de> Deserialize<'de> for V {
    fn deserialize<D>(deserializer: D) -> Result<V, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = i32::deserialize(deserializer)?;
        Ok(V::from_raw(raw))
    }
}

impl WaterfallResponse {
    pub fn is_empty(&self) -> bool {
        self.txs_seen
            .values()
            .flat_map(|v| v.iter())
            .all(|a| a.is_empty())
    }
}

/// Proof of inclusion of a transaction in a block, in the format of Esplora
///
/// It isn't verified by the client: to do it, compute the root from the txid and `merkle`, and
/// compare it with the one in the header of the block at `block_height`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct MerkleProof {
    /// The height of the block including the transaction
    pub block_height: u32,
    /// The sibling hashes from the leaf to the root, empty if the block has only one transaction
    ///
    /// They are not txids, except the first, but they have the same byte order.
    pub merkle: Vec<Txid>,
    /// The position of the transaction in the block, starting from 0
    pub pos: usize,
}

/// The confirmation status of a transaction, in the format of Esplora
///
/// The fields of the block are `None` if the transaction isn't confirmed.
#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TxStatus {
    pub confirmed: bool,
    pub block_height: Option<u32>,
    pub block_hash: Option<BlockHash>,
    pub block_time: Option<u64>,
}

#[cfg(any(feature = "blocking", feature = "async"))]
impl TxStatus {
    /// The status in the headers of a raw transaction, `header` returns the value of one.
    ///
    /// It's `None` if any is missing or invalid, for the caller to ask for the status.
    pub(crate) fn from_headers<'a>(header: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        Some(TxStatus {
            confirmed: true,
            block_height: Some(header("x-block-height")?.parse().ok()?),
            block_hash: Some(header("x-block-hash")?.parse().ok()?),
            block_time: Some(header("x-block-time")?.parse().ok()?),
        })
    }
}

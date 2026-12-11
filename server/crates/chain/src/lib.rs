//! Chain access layer for Cachet.
//!
//! This crate owns every interaction with the Zcash chain (regtest and the
//! public ZSA testnet; a mainnet ZSA would first have to be carried over to
//! the Ironwood pool, see SECURITY.md). With the other protocol crates
//! (`notes`, `swap` and the two wasm engines) it is where the QED-it
//! protocol forks may be imported; `cachet-domain` and `cachet-index` never
//! see them, and `cachet-api` reaches them only through this crate and
//! `cachet-swap` (ADR-001, README "protocol boundary").
//!
//! The [`ChainBackend`] trait is the boundary: `cachet-api` consumes it, and
//! implementations live here. [`memory::InMemoryChain`] is a deterministic
//! test double; [`zsa`] is the OrchardZSA implementation on the QEDIT stack.

pub mod memory;
pub mod zsa;

/// The Orchard roots a wallet can still build on: the final root of each of
/// the last [`ANCHOR_WINDOW`] blocks, with the latest height it stood at
/// (a root lasts as long as no block adds Orchard notes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecentAnchors {
    pub tip_height: u64,
    latest: std::collections::HashMap<[u8; 32], u64>,
}

/// The Orchard note commitment tree after a block, as a node serializes
/// it: what a wallet born at that block starts from instead of reading the
/// chain from its first block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrchardTreeState {
    pub height: u64,
    /// zcashd's `CommitmentTree` encoding of the tree's frontier, hex.
    pub final_state: String,
    /// The tree's root, hex, as the node reports it.
    pub final_root: Option<String>,
}

/// How many blocks back an anchor stays usable: a wallet keeps checkpoints
/// for that many (`MAX_CHECKPOINTS` in cachet-notes, which the browser's
/// mint engine compiles; kept equal here rather than exported from there,
/// so the engine's bytes do not move for a server-side check).
pub const ANCHOR_WINDOW: u64 = 100;

impl RecentAnchors {
    /// From `(height, root)` pairs; roots of blocks outside the window are
    /// dropped.
    pub fn new(tip_height: u64, roots: impl IntoIterator<Item = (u64, [u8; 32])>) -> Self {
        let low = tip_height.saturating_sub(ANCHOR_WINDOW - 1);
        let mut latest = std::collections::HashMap::new();
        for (height, root) in roots {
            if (low..=tip_height).contains(&height) {
                let entry = latest.entry(root).or_insert(height);
                *entry = (*entry).max(height);
            }
        }
        Self { tip_height, latest }
    }

    /// Blocks since `anchor` was last the chain's Orchard root, or `None`
    /// when it is not a root of any recent block (invented, or too old).
    pub fn age(&self, anchor: &[u8; 32]) -> Option<u64> {
        self.latest
            .get(anchor)
            .map(|height| self.tip_height.saturating_sub(*height))
    }
}

/// Build (and cache, process-wide) the Orchard ZSA proving key so the
/// first mint of this process does not pay for it. Costs seconds of CPU;
/// call it from a background thread at boot on instances that sign
/// (read-only deployments never prove and should skip it). The cache
/// itself is zcash_primitives' own, one key per circuit version.
pub fn prepare_proving() {
    let _ = zcash_primitives::transaction::builder::cached_orchard_proving_key(
        orchard::circuit::OrchardCircuitVersion::ZSA,
    );
}

use async_trait::async_trait;
use cachet_domain::{
    AccountBalances, AssetEvent, AssetId, AssetSummary, BurnRequest, CollectionSummary,
    DecodedTransaction, IssuanceReceipt, IssuanceRequest, TransferRequest, TxId,
};

/// Errors surfaced by chain backends.
#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    /// The node rejected the transaction or request as invalid.
    #[error("rejected by node: {reason}")]
    Rejected { reason: String },

    /// The asset does not exist on the chain this backend is connected to.
    #[error("unknown asset: {0}")]
    UnknownAsset(AssetId),

    /// Neither the chain nor the mempool holds this transaction.
    #[error("unknown transaction: {0}")]
    UnknownTransaction(TxId),

    /// Further issuance was attempted on a finalized asset.
    #[error("asset {0} is finalized; no further issuance is allowed")]
    AssetFinalized(AssetId),

    /// The wallet does not hold enough spendable units of the asset.
    #[error("insufficient funds: needed {needed}, spendable {available}")]
    InsufficientFunds { needed: u64, available: u64 },

    /// The recipient could not be resolved to a valid shielded address.
    #[error("invalid recipient: {reason}")]
    InvalidRecipient { reason: String },

    /// The node is unreachable or misbehaving; retrying later may succeed.
    #[error("node unavailable: {reason}")]
    Unavailable { reason: String },
}

/// Description of the chain a backend is connected to, for display and
/// safety interlocks (the console refuses value-bearing actions when the
/// network is not the expected one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainInfo {
    /// Human-readable network name, e.g. `regtest` or `zsa-testnet`.
    pub network: String,
    /// Current chain tip height as seen by the node.
    pub tip_height: u64,
}

/// The single boundary between Cachet and the Zcash chain.
///
/// Implementations must be safe to share across request handlers
/// (`Send + Sync`) and must map every failure into a [`ChainError`] variant
/// that callers can act on.
#[async_trait]
pub trait ChainBackend: Send + Sync {
    /// Identify the connected network and its tip.
    async fn chain_info(&self) -> Result<ChainInfo, ChainError>;

    /// Submit an issuance transaction. The receipt carries the txid and the
    /// minted asset's id. Acceptance is not finality.
    async fn issue(&self, request: IssuanceRequest) -> Result<IssuanceReceipt, ChainError>;

    /// Mint several assets in ONE transaction: a single issuance bundle
    /// carrying one action per request, under one authorizing signature
    /// (standard ZIP 227 batching). Receipts come back in request order and
    /// share a txid. Callers validate the batch shape via
    /// [`cachet_domain::asset::validate_issuance_batch`].
    async fn issue_batch(
        &self,
        requests: Vec<IssuanceRequest>,
    ) -> Result<Vec<IssuanceReceipt>, ChainError>;

    /// Record the plaintext description of an asset observed on chain,
    /// after verifying it hashes to the on-chain commitment (ZIP 227
    /// assetDescHash). Permissionless by design: the chain only stores the
    /// hash, so a matching preimage is definitionally correct and the
    /// registry cannot be lied to. Rejects on mismatch.
    async fn resolve_description(
        &self,
        asset_id: AssetId,
        description: &str,
    ) -> Result<(), ChainError>;

    /// Read the current on-chain state of one asset, with its journaled
    /// description when this instance knows it (same shape as a `list_assets`
    /// row, so detail lookups need no second query).
    async fn asset_state(&self, asset_id: AssetId) -> Result<AssetSummary, ChainError>;

    /// List every asset observed on the chain, most recently created first.
    async fn list_assets(&self) -> Result<Vec<AssetSummary>, ChainError>;

    /// One page of that listing, filtered and ordered as the caller asked,
    /// with the counts a pager needs. The default reads the whole listing
    /// and cuts it here; a backend with an index answers from it instead,
    /// and must return the same thing.
    async fn list_assets_page(
        &self,
        query: &cachet_domain::AssetListQuery,
    ) -> Result<cachet_domain::AssetListPage, ChainError> {
        Ok(query.apply(self.list_assets().await?))
    }

    /// Descriptions this instance keeps for assets the chain no longer
    /// carries, with the total. A backend without a journal keeps nothing.
    async fn kept_off_chain(
        &self,
        _limit: usize,
        _offset: usize,
    ) -> Result<(Vec<(AssetId, String)>, usize), ChainError> {
        Ok((Vec::new(), 0))
    }

    /// The kept description of one asset the chain no longer carries.
    async fn kept_description(&self, _asset_id: AssetId) -> Result<Option<String>, ChainError> {
        Ok(None)
    }

    /// The Orchard roots of the last [`ANCHOR_WINDOW`] blocks, to check a
    /// swap offer's anchor against. `None` when this backend keeps no
    /// Orchard tree to read.
    async fn recent_anchors(&self) -> Result<Option<std::sync::Arc<RecentAnchors>>, ChainError> {
        Ok(None)
    }

    /// The Orchard tree after the current tip, for a wallet born now.
    /// `None` when this backend keeps no Orchard tree to read.
    async fn orchard_tree_state(&self) -> Result<Option<OrchardTreeState>, ChainError> {
        Ok(None)
    }

    /// Make the next `recent_anchors` ask the node instead of answering
    /// from a cache: an anchor missing from a few seconds' old answer may
    /// be the root of the block that just landed.
    async fn refresh_anchors(&self) {}

    /// Chain-level collections: assets grouped by issuance key (the only
    /// provenance statement the chain itself makes), largest first.
    async fn collections(&self) -> Result<Vec<CollectionSummary>, ChainError>;

    /// Spendable balances of the wallet's tracked accounts (empty holdings
    /// omitted).
    async fn wallet_balances(&self) -> Result<Vec<AccountBalances>, ChainError>;

    /// Public events of an asset's life (issuances, burns, finalization),
    /// oldest first. Transfers are shielded and never listed.
    async fn asset_events(&self, asset_id: AssetId) -> Result<Vec<AssetEvent>, ChainError>;

    /// The public ZSA content of one transaction (issuance, burns, and how
    /// many shielded actions it carries), mined or still in the mempool.
    async fn decode_transaction(&self, txid: TxId) -> Result<DecodedTransaction, ChainError>;

    /// Move units of an asset from the wallet to a recipient.
    async fn transfer(&self, request: TransferRequest) -> Result<TxId, ChainError>;

    /// Permanently destroy units of an asset held by the wallet.
    async fn burn(&self, request: BurnRequest) -> Result<TxId, ChainError>;

    /// Relay a fully signed transaction built elsewhere (the browser mint
    /// engine) to the chain. The instance signs nothing and can refuse to
    /// relay, but never alter: acceptance is the chain's decision. Only
    /// shielded-protocol transactions are accepted (issuance bundles, and
    /// Orchard transfer/burn bundles) — this is a ZSA relay, not a general
    /// broadcast service. The receipt reports what the relayed bytes
    /// contained (public facts read from the transaction itself), so the
    /// API layer can notify without touching protocol types.
    async fn relay(&self, tx_bytes: Vec<u8>) -> Result<RelayReceipt, ChainError>;

    /// Raw transactions of a block range, in consensus order (every
    /// transaction of every block, coinbase included). Public chain data,
    /// identical for every caller: browser wallets fetch this to scan for
    /// their own notes locally — the server never learns which notes are
    /// theirs (PRIVACY.md). A page holds at most `limit` blocks, and may
    /// hold fewer (a backend bounds it in bytes too), but never none short
    /// of the tip: callers go on from the last height returned.
    async fn raw_transactions(
        &self,
        start_height: u64,
        limit: u64,
    ) -> Result<RawBlocks, ChainError>;
}

/// What a relayed transaction contained — public facts read from the
/// signed bytes, so callers (webhooks, logs) never parse protocol types.
#[derive(Debug, Clone)]
pub struct RelayReceipt {
    pub txid: TxId,
    /// Asset ids minted by the transaction's issuance bundle, if any
    /// (empty for pure transfers/burns).
    pub issued_assets: Vec<AssetId>,
}

/// A page of raw blocks for client-side scanning.
#[derive(Debug, Clone)]
pub struct RawBlocks {
    /// Chain tip at the time of the call, so clients know when to stop.
    pub tip_height: u64,
    pub blocks: Vec<RawBlock>,
}

/// One block's transactions, consensus order, hex-encoded. Shared, not
/// copied, with a backend's block cache: a page of cached blocks costs no
/// second copy of their bytes.
#[derive(Debug, Clone)]
pub struct RawBlock {
    pub height: u64,
    pub txs: std::sync::Arc<[String]>,
}

#[cfg(test)]
mod anchor_tests {
    use super::*;

    #[test]
    fn a_root_ages_from_the_last_block_it_stood_at() {
        // Root A stood at 400..=450, root B from 451; tip 500.
        let roots =
            (400..=500).map(|height| (height, if height <= 450 { [1; 32] } else { [2; 32] }));
        let anchors = RecentAnchors::new(500, roots);
        assert_eq!(anchors.age(&[2; 32]), Some(0));
        assert_eq!(anchors.age(&[1; 32]), Some(50));
        assert_eq!(anchors.age(&[3; 32]), None);
    }

    #[test]
    fn roots_older_than_the_window_are_forgotten() {
        let anchors = RecentAnchors::new(500, [(400, [1; 32]), (401, [2; 32])]);
        // 401 is the oldest height a wallet at 500 still checkpoints.
        assert_eq!(anchors.age(&[1; 32]), None);
        assert_eq!(anchors.age(&[2; 32]), Some(ANCHOR_WINDOW - 1));
    }
}

//! OrchardZSA chain backend: real issuance against a (regtest) Zebra node
//! running the QEDIT ZSA stack.
//!
//! Flow per issuance (mirrors the reference `zcash_tx_tool` scenarios):
//! 1. build a vZSA transaction whose issuance bundle mints the requested
//!    amount (optionally finalizing the asset),
//! 2. assemble a block from the node's `getblocktemplate` and submit it —
//!    the QEDIT regtest has no miner, so the client mines,
//! 3. confirm acceptance by watching the chain tip advance.
//!
//! Asset state is derived by scanning the chain (see [`scan`]).

mod block;
mod decode;
mod keys;
mod rpc;
mod scan;
mod wallet;

pub use keys::generate_seed_phrase;

use async_trait::async_trait;
use cachet_domain::{
    AccountBalances, AssetEvent, AssetId, AssetSummary, BurnRequest, Holding, IssuanceReceipt,
    IssuanceRequest, Recipient, TransferRequest, TxId,
};
use nonempty::NonEmpty;
use orchard::issuance::{IssueInfo, compute_asset_desc_hash};
use orchard::keys::SpendAuthorizingKey;
use orchard::note::{AssetBase, AssetId as OrchardAssetId};
use orchard::tree::MerklePath;
use orchard::value::NoteValue;
use orchard::{Address, Anchor, Note};
use rand::rngs::OsRng;
use zcash_primitives::transaction::Transaction;
use zcash_primitives::transaction::builder::{BuildConfig, Builder, BundlePadding};
use zcash_primitives::transaction::fees::zip317::{FeeError, FeeRule};
use zcash_proofs::prover::LocalTxProver;
use zcash_protocol::consensus::REGTEST_NETWORK;
use zcash_protocol::memo::MemoBytes;
use zcash_protocol::value::Zatoshis;
use zcash_transparent::builder::TransparentSigningSet;

use crate::{ChainBackend, ChainError, ChainInfo, RawBlock, RawBlocks};
use keys::IssuerKeys;
use rpc::NodeRpc;
use wallet::{HotWallet, SelectedInputs, TRACKED_ACCOUNTS};

/// Configuration for the OrchardZSA backend.
#[derive(Debug, Clone)]
pub struct ZsaConfig {
    /// Zebra JSON-RPC endpoint, e.g. `http://127.0.0.1:18232` or
    /// `https://dev.zebra.zsa-test.net:443`.
    pub node_url: String,
    /// BIP-39 issuer seed phrase. Regtest/testnet only (PRIVACY.md P3).
    /// On shared networks this MUST be a private phrase: the tx_tool demo
    /// seed is public knowledge, and both note spending and asset-id
    /// derivation hang off it.
    pub seed_phrase: String,
    /// Label reported by `chain_info`, e.g. `regtest` / `zsa-testnet`.
    pub network_label: String,
    /// First block the wallet and asset scans consider (the issuer's
    /// "birthday"). 1 on regtest; on the long-lived public testnet, set to
    /// the height where this issuer started operating — earlier blocks
    /// cannot contain our notes, and the registry documents that it covers
    /// assets from this height onward.
    pub scan_start_height: u64,
}

impl ZsaConfig {
    /// Regtest defaults matching the QEDIT tx_tool test wallet, so assets
    /// issued here are cross-checkable against the reference scenarios.
    pub fn regtest(node_url: impl Into<String>) -> Self {
        Self {
            node_url: node_url.into(),
            seed_phrase: "fabric dilemma shift time border road fork license among uniform \
                          early laundry caution deer stamp"
                .to_owned(),
            network_label: "regtest".to_owned(),
            scan_start_height: 1,
        }
    }

    /// The public ZSA testnet operated by QEDIT, on their `zsa1` line
    /// (Zebra 5.2.0, the fixed Orchard circuit this build proves for).
    /// The older node at `dev.zebra.zsa-test.net` verifies with the old
    /// circuit and rejects this build's proofs. `CACHET_NODE_URL` overrides.
    pub fn zsa_testnet(seed_phrase: impl Into<String>, scan_start_height: u64) -> Self {
        Self {
            node_url: "https://rpc.test-zsa.org:443".to_owned(),
            seed_phrase: seed_phrase.into(),
            network_label: "zsa-testnet".to_owned(),
            scan_start_height,
        }
    }
}

pub struct OrchardZsaBackend {
    rpc: NodeRpc,
    keys: IssuerKeys,
    network_label: String,
    scan_start_height: u64,
    /// Optional Postgres registry cache (shared with the API's metadata
    /// store). Absent → every listing is a full chain scan (always
    /// correct, fine at regtest scale).
    index: Option<std::sync::Arc<cachet_index::AssetIndex>>,
    /// Serializes index syncs: deltas are additive, so two concurrent
    /// syncs folding the same block range would double-count supplies.
    sync_lock: tokio::sync::Mutex<()>,
    /// Raised by a read that found the index stale; the background loop
    /// wakes on it and folds. Readers themselves never fold: a fold commits
    /// to the database, and on a slow disk that commit is seconds a
    /// visitor would otherwise spend waiting for a page.
    sync_wanted: tokio::sync::Notify,
    /// Raised by the background loop after each sync attempt; a read that
    /// asked for one waits on it, briefly.
    synced: tokio::sync::Notify,
    /// When the index was last found at the chain tip. A read within
    /// `INDEX_FRESH_FOR` of it answers from the index as it stands, without
    /// asking the node and without queuing behind other reads. Cleared by
    /// every block this instance submits, so its own writes show at once.
    index_synced_at: std::sync::Mutex<Option<std::time::Instant>>,
    /// Counts the blocks this instance submitted. A sync that started before
    /// one of them landed read an older tip: it must not mark the index
    /// fresh, or the instance's own write would stay out of sight for the
    /// length of the window.
    index_writes: std::sync::atomic::AtomicU64,
    /// The chain tip as last read, for the public `chain_info` only: every
    /// open page polls it, and each read is a block template from the node.
    /// Cleared with `index_synced_at`. Syncs always ask the node.
    chain_info_cache: std::sync::Mutex<Option<(std::time::Instant, ChainInfo)>>,
    /// Incrementally synced hot wallet: rebuilt from scratch only when the
    /// chain resets under it. The mutex both caches and serializes.
    wallet_cache: tokio::sync::Mutex<Option<WalletCache>>,
    /// Serializes relayed-transaction mining: two concurrent relays would
    /// race each other for the same template height and one would lose.
    relay_lock: tokio::sync::Mutex<()>,
    /// Immutable-block page cache for `raw_transactions`: heights at least
    /// `REORG_MARGIN` below the tip never change, so each is fetched from
    /// the node once while it is held. Bounded in bytes (see
    /// [`DEFAULT_BLOCK_CACHE_BYTES`]). Cleared when the chain resets under
    /// us (tip below a cached height — routine on regtest).
    block_cache: tokio::sync::RwLock<BlockCache>,
    /// Recent Orchard roots by height, with each block's hash, for
    /// `recent_anchors`; refreshed at most every few seconds.
    anchor_cache: tokio::sync::Mutex<AnchorCache>,
    /// Raised by every block this instance submits (and on request): the
    /// next `recent_anchors` asks the node rather than its cache.
    anchors_stale: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct AnchorCache {
    checked_at: Option<std::time::Instant>,
    /// height -> (block hash, final Orchard root; none before Orchard)
    roots: std::collections::BTreeMap<u64, (String, Option<[u8; 32]>)>,
    answer: Option<std::sync::Arc<crate::RecentAnchors>>,
}

/// Memory the block page cache may hold by default: 96 MiB, a fifth of the
/// public instance's 512 MiB container. `CACHET_BLOCK_CACHE_MB` sets it
/// (read by the server binary; `0` caches nothing, every page then comes
/// from the node). The cache used to have no bound and was filled from
/// height 1: memory that grew with the chain, until the container died.
pub const DEFAULT_BLOCK_CACHE_BYTES: usize = 96 * 1024 * 1024;

/// What one `raw_transactions` page may hold, in hex: about 4 MiB, never
/// less than one block. A hundred blocks can be a hundred full blocks;
/// this keeps what one request costs the instance (and its memory, while
/// the page is serialized) the same whatever the chain carries.
const RAW_PAGE_BYTES: usize = 4 * 1024 * 1024;

/// Cached raw transactions by height, within a memory budget, plus the
/// highest height ever cached (for chain-reset detection).
///
/// Past the budget the lowest heights go first: wallets read the newest
/// blocks the most (a wallet born now starts at the tip), and a block is
/// only ever kept at the expense of older ones, never of newer ones. The
/// warm-up fills it from the tip down for the same reason, and stops where
/// the budget does (see `warm_block_cache`).
struct BlockCache {
    blocks: std::collections::BTreeMap<u64, std::sync::Arc<[String]>>,
    max_height: u64,
    /// What the cached blocks cost, as [`block_cost`] counts it.
    bytes: usize,
    budget: usize,
}

/// What a block costs the cache: its transactions' hex, and the small
/// fixed overheads of a `String` each and an entry, so that a chain of
/// near-empty blocks is bounded too.
fn block_cost(txs: &[String]) -> usize {
    const ENTRY_OVERHEAD: usize = 64;
    ENTRY_OVERHEAD
        + txs
            .iter()
            .map(|tx| tx.len() + std::mem::size_of::<String>())
            .sum::<usize>()
}

impl BlockCache {
    fn new(budget: usize) -> Self {
        Self {
            blocks: Default::default(),
            max_height: 0,
            bytes: 0,
            budget,
        }
    }

    /// Forget everything (a reset), keeping the budget.
    fn clear(&mut self) {
        *self = Self::new(self.budget);
    }

    /// Whether a block at `height` could be kept: there is room left for a
    /// block of the average size held so far, or an older block to make
    /// room. Asked before fetching, so a full cache costs the warm-up no
    /// fetch of a block it would only drop.
    fn has_room_for(&self, height: u64) -> bool {
        let average = self.bytes / self.blocks.len().max(1);
        self.bytes + average.max(1) <= self.budget
            || self
                .blocks
                .first_key_value()
                .is_some_and(|(lowest, _)| *lowest < height)
    }

    /// Keep a block, making room from the oldest heights below it if the
    /// budget needs it. `false` when it cannot stay: larger than the room
    /// that older blocks could free.
    fn insert(&mut self, height: u64, txs: std::sync::Arc<[String]>) -> bool {
        let cost = block_cost(&txs);
        if cost > self.budget {
            return false;
        }
        if let Some(previous) = self.blocks.remove(&height) {
            self.bytes -= block_cost(&previous);
        }
        while self.bytes + cost > self.budget {
            match self.blocks.first_key_value() {
                Some((lowest, _)) if *lowest < height => {
                    if let Some((_, evicted)) = self.blocks.pop_first() {
                        self.bytes -= block_cost(&evicted);
                    }
                }
                _ => return false,
            }
        }
        self.blocks.insert(height, txs);
        self.bytes += cost;
        self.max_height = self.max_height.max(height);
        true
    }
}

/// Blocks fewer than this many confirmations below the tip are served
/// fresh, never cached: deeper reorgs than this do not happen in practice
/// on the target networks, and a regtest reset clears the cache anyway.
const REORG_MARGIN: u64 = 6;

/// The cached wallet plus the chain position it is synced to.
struct WalletCache {
    wallet: HotWallet,
    tip_height: u64,
    tip_hash: String,
}

/// One asset of a batch issuance, resolved and preflighted.
struct BatchIssueItem {
    desc_hash: [u8; 32],
    amount: u64,
    finalize: bool,
    first_issuance: bool,
    asset: AssetBase,
}

impl OrchardZsaBackend {
    pub fn new(config: ZsaConfig) -> Result<Self, ChainError> {
        Ok(Self {
            rpc: NodeRpc::new(config.node_url),
            keys: IssuerKeys::from_seed_phrase(&config.seed_phrase)?,
            network_label: config.network_label,
            scan_start_height: config.scan_start_height.max(1),
            index: None,
            sync_lock: tokio::sync::Mutex::new(()),
            sync_wanted: tokio::sync::Notify::new(),
            synced: tokio::sync::Notify::new(),
            index_synced_at: std::sync::Mutex::new(None),
            index_writes: std::sync::atomic::AtomicU64::new(0),
            chain_info_cache: std::sync::Mutex::new(None),
            wallet_cache: tokio::sync::Mutex::new(None),
            relay_lock: tokio::sync::Mutex::new(()),
            block_cache: tokio::sync::RwLock::new(BlockCache::new(DEFAULT_BLOCK_CACHE_BYTES)),
            anchor_cache: tokio::sync::Mutex::new(AnchorCache::default()),
            anchors_stale: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Attach a Postgres index used as a registry cache for listings.
    pub fn with_index(mut self, index: std::sync::Arc<cachet_index::AssetIndex>) -> Self {
        self.index = Some(index);
        self
    }

    /// Override the scan start height (issuer birthday) after construction
    /// — used when the operator defaults it to the current tip at startup.
    pub fn set_scan_start_height(&mut self, height: u64) {
        self.scan_start_height = height.max(1);
    }

    /// Set the block page cache's memory budget, in bytes (default
    /// [`DEFAULT_BLOCK_CACHE_BYTES`]; `0` caches nothing).
    pub fn with_block_cache_budget(mut self, bytes: usize) -> Self {
        self.block_cache = tokio::sync::RwLock::new(BlockCache::new(bytes));
        self
    }

    /// Fill the immutable-block page cache up to the reorg margin, so the
    /// FIRST wallet scan of any visitor is as fast as a repeat one.
    ///
    /// From the newest block down, and only as far as the budget goes: the
    /// newest blocks are the ones wallets read, and once the cache is full
    /// an older block could only push out a newer one. Each pass fetches
    /// what the cache lacks from the cutoff down (the first pass after boot
    /// is RPC-bound; later ones mostly find the new blocks), then stops at
    /// the first block it could not keep, so a full cache costs a pass a
    /// walk through memory and at most one node fetch, never the chain.
    pub async fn warm_block_cache(&self) -> Result<(), ChainError> {
        let tip_height = self.chain_info().await?.tip_height;
        self.clear_block_cache_on_reset(tip_height).await;
        let cutoff = tip_height.saturating_sub(REORG_MARGIN);
        let mut height = cutoff;
        let mut fetched = 0u64;
        while height >= 1 {
            // Past what the cache already holds, under one read lock.
            {
                let cache = self.block_cache.read().await;
                while height >= 1 && cache.blocks.contains_key(&height) {
                    height -= 1;
                }
                if height == 0 || !cache.has_room_for(height) {
                    break;
                }
            }
            let txs = self.fetch_block(height).await?;
            if !self.block_cache.write().await.insert(height, txs) {
                break;
            }
            fetched += 1;
            height -= 1;
        }
        if fetched > 0 {
            let cache = self.block_cache.read().await;
            tracing::info!(
                fetched,
                up_to = cutoff,
                cached_blocks = cache.blocks.len(),
                cached_bytes = cache.bytes,
                "block page cache warmed"
            );
        }
        Ok(())
    }

    /// A tip below a cached height means the chain was reset under us
    /// (routine on regtest): drop the whole cache.
    async fn clear_block_cache_on_reset(&self, tip_height: u64) {
        if self.block_cache.read().await.max_height <= tip_height {
            return;
        }
        let mut cache = self.block_cache.write().await;
        if cache.max_height > tip_height {
            tracing::info!("chain reset detected; clearing the block page cache");
            cache.clear();
        }
    }

    /// Every transaction of the block at `height`, raw hex, from the node.
    async fn fetch_block(&self, height: u64) -> Result<std::sync::Arc<[String]>, ChainError> {
        let summary = self.rpc.block_summary(height).await?;
        let mut txs = Vec::with_capacity(summary.tx_ids.len());
        for txid in &summary.tx_ids {
            txs.push(self.rpc.raw_transaction(txid).await?);
        }
        Ok(txs.into())
    }

    /// Bring the registry index up to the chain tip now. No-op without an
    /// index. Used by the server's background sync loop so the first
    /// visitor never pays for a cold catch-up scan.
    pub async fn sync_registry(&self) -> Result<(), ChainError> {
        let result = match &self.index {
            Some(index) => self.sync_index(index).await,
            None => Ok(()),
        };
        // Whatever happened, the readers waiting on this attempt go on.
        self.synced.notify_waiters();
        result
    }

    /// Bring the index up to the chain tip, wiping it first when the chain
    /// was reset or reorged past the checkpoint (routine on the ephemeral
    /// regtest).
    /// What a read does before answering from the index. A stale index
    /// wakes the background loop, and the read waits for that fold, but
    /// only for `READ_WAIT`: past it, the index is answered from as it
    /// stands (it is always a complete picture, see `AssetIndex::replace`).
    ///
    /// Readers used to fold a few blocks themselves. A fold commits to the
    /// database, and on a busy disk one commit can take seconds: during a
    /// minting spree the one reader that won the lock paid tens of seconds
    /// for a listing. Now the loop folds, and a read waits a bounded
    /// moment for it, enough that whoever just minted or burned sees it on
    /// the next page, never enough to be a stall.
    ///
    /// Only an index that has never been built makes a reader wait for the
    /// whole sync: there is nothing to answer from yet.
    async fn sync_index_for_read(
        &self,
        index: &cachet_index::AssetIndex,
    ) -> Result<(), ChainError> {
        if self.index_is_fresh() {
            return Ok(());
        }
        let built = index
            .checkpoint()
            .await
            .map_err(|error| ChainError::Unavailable {
                reason: format!("asset index: {error}"),
            })?
            .is_some();
        if !built {
            return self.sync_index(index).await;
        }
        // Register before asking, so the wake-up cannot slip in between.
        let synced = self.synced.notified();
        tokio::pin!(synced);
        synced.as_mut().enable();
        self.sync_wanted.notify_one();
        // Past the budget the answer is simply the index as it stands.
        let _ = tokio::time::timeout(Self::READ_WAIT, synced).await;
        Ok(())
    }

    /// The most a read waits for the fold it asked for.
    const READ_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

    /// Resolves when a read has found the index stale since the last call
    /// (or immediately, if one did while nobody was waiting). The background
    /// loop waits on this between its ticks, so a stale index is folded
    /// within a fold's own duration instead of at the next tick.
    pub async fn sync_wanted(&self) {
        self.sync_wanted.notified().await;
    }

    /// Bring the index to the chain tip, however far that is, waiting for
    /// any sync already running. For the background loop, and for the paths
    /// that must see the chain as it is (resolving a description against an
    /// asset minted a moment ago).
    async fn sync_index(&self, index: &cachet_index::AssetIndex) -> Result<(), ChainError> {
        if self.index_is_fresh() {
            return Ok(());
        }
        // One sync at a time: concurrent folds of the same range would
        // apply the same additive deltas repeatedly. Waiters re-read the
        // checkpoint after acquiring the lock, so they see the finished
        // sync and fold nothing.
        let guard = self.sync_lock.lock().await;
        self.sync_index_locked(index, None, guard).await
    }

    /// `at_most`: give up, leaving the index as it stands, when more blocks
    /// than this separate it from the tip.
    async fn sync_index_locked(
        &self,
        index: &cachet_index::AssetIndex,
        at_most: Option<u64>,
        _guard: tokio::sync::MutexGuard<'_, ()>,
    ) -> Result<(), ChainError> {
        // Whoever held the lock may just have done the work.
        if self.index_is_fresh() {
            return Ok(());
        }

        let map_index_error = |error: cachet_index::IndexError| ChainError::Unavailable {
            reason: format!("asset index: {error}"),
        };

        let writes_at_start = self.index_writes.load(std::sync::atomic::Ordering::SeqCst);
        let tip_height = self.chain_info_inner().await?.tip_height;

        // Validate the stored checkpoint against the live chain. A chain
        // that was reset or reorganised is folded again from the start, and
        // the result replaces the index in one go: nothing is emptied first.
        let mut from_height = self.scan_start_height;
        let mut replacing = false;
        match index.checkpoint().await.map_err(map_index_error)? {
            Some(checkpoint) if checkpoint.tip_height <= tip_height => {
                let on_chain = self.rpc.block_summary(checkpoint.tip_height).await?;
                if on_chain.hash == checkpoint.tip_hash {
                    from_height = checkpoint.tip_height + 1;
                } else {
                    replacing = true;
                }
            }
            // Chain shrank below the checkpoint: definite reset.
            Some(_) => replacing = true,
            None => {}
        }

        if from_height > tip_height && !replacing {
            self.mark_index_synced(writes_at_start);
            return Ok(());
        }
        if at_most.is_some_and(|blocks| tip_height.saturating_sub(from_height) >= blocks) {
            // Too far for a reader: the background loop does it.
            return Ok(());
        }

        let mut fold = scan::AssetFold::default();
        scan::for_each_transaction_in(&self.rpc, from_height, tip_height, |height, tx| {
            fold.fold(height, tx);
            Ok(())
        })
        .await?;

        let events: Vec<cachet_index::EventRow> = fold
            .take_events()
            .into_iter()
            .map(|event| cachet_index::EventRow {
                asset_id: event.asset_id,
                height: event.height,
                txid: event.txid,
                kind: event.kind,
                amount: event.amount,
            })
            .collect();
        let deltas: Vec<cachet_index::AssetDelta> = fold
            .into_ordered()
            .into_iter()
            .map(|(asset_id, state)| cachet_index::AssetDelta {
                asset_id,
                issued: state.issued,
                burned: state.burned,
                finalized: state.finalized,
                asset_desc_hash: state.desc_hash,
                issuer_ik: state.issuer_ik,
            })
            .collect();

        let tip_hash = self.rpc.block_summary(tip_height).await?.hash;
        let checkpoint = cachet_index::Checkpoint {
            tip_height,
            tip_hash,
        };
        if replacing {
            index.replace(&deltas, &events, checkpoint).await
        } else {
            index.apply(&deltas, &events, checkpoint).await
        }
        .map_err(map_index_error)?;
        self.mark_index_synced(writes_at_start);
        Ok(())
    }

    /// How long a sync stands for the reads that follow it. Short against
    /// the block time and against the console's polling, long against the
    /// cost it removes: two node calls per read, one read at a time.
    const INDEX_FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(3);

    fn index_is_fresh(&self) -> bool {
        self.index_synced_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some_and(|at| at.elapsed() < Self::INDEX_FRESH_FOR)
    }

    /// `writes_at_start`: what `index_writes` read before the sync asked for
    /// the tip. If a block of ours landed since, this sync is already old.
    fn mark_index_synced(&self, writes_at_start: u64) {
        if self.index_writes.load(std::sync::atomic::Ordering::SeqCst) != writes_at_start {
            return;
        }
        *self
            .index_synced_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(std::time::Instant::now());
    }

    /// The chain is about to move under the index, or just did.
    fn mark_index_stale(&self) {
        self.index_writes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self
            .index_synced_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .chain_info_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.anchors_stale
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The asset id our issuer key produces for a description — known
    /// before any issuance (ZIP 227 derivation). Errors on descriptions the
    /// domain layer would reject.
    pub fn asset_id_for_description(&self, description: &str) -> Result<AssetId, ChainError> {
        if description.is_empty() {
            return Err(ChainError::Rejected {
                reason: "asset description must not be empty".to_owned(),
            });
        }
        let asset = self.asset_for_desc_hash(Self::desc_hash(description));
        Ok(AssetId::from_bytes(asset.to_bytes()))
    }

    /// The asset an issuance under `description` creates for our issuer key
    /// (ZIP 227: derived from the validating key and the description hash).
    fn asset_for_desc_hash(&self, asset_desc_hash: [u8; 32]) -> AssetBase {
        AssetBase::custom(&OrchardAssetId::new_v0(
            &self.keys.issuance_validating_key(),
            &asset_desc_hash,
        ))
    }

    fn desc_hash(description: &str) -> [u8; 32] {
        compute_asset_desc_hash(
            &NonEmpty::from_slice(description.as_bytes())
                .expect("domain guarantees a non-empty description"),
        )
    }

    /// Build one issuance transaction minting every item in the batch: a
    /// single issuance bundle, one IssueAction per item, one authorizing
    /// signature (standard ZIP 227 batching). CPU-heavy (Halo2 proving for
    /// the mandatory Orchard action) — call inside `spawn_blocking`.
    fn build_issue_transaction(
        keys: &IssuerKeys,
        target_height: u32,
        items: &[BatchIssueItem],
    ) -> Result<Transaction, ChainError> {
        let build_error = |stage: &str| {
            let stage = stage.to_owned();
            move |error: String| ChainError::Rejected {
                reason: format!("issuance transaction {stage} failed: {error}"),
            }
        };
        let (first, rest) = items.split_first().expect("batch is validated non-empty");

        let mut builder = Builder::new(
            REGTEST_NETWORK,
            target_height.into(),
            BuildConfig::Standard {
                sapling_anchor: None,
                orchard_anchor: None,
                // vZSA carries the ZSA bundle in the Ironwood slot. Issuance
                // spends no notes; the empty-tree anchor is valid for
                // output-only bundles.
                ironwood_anchor: Some(Anchor::empty_tree()),
                orchard_padding: BundlePadding::DEFAULT,
                ironwood_padding: BundlePadding::DEFAULT,
            },
        );

        builder
            .init_issuance_bundle::<FeeError>(
                keys.issuance_key(),
                first.desc_hash,
                Some(IssueInfo {
                    recipient: keys.issuance_address(),
                    value: NoteValue::from_raw(first.amount),
                }),
                first.first_issuance,
                OsRng,
            )
            .map_err(|error| build_error("issuance bundle")(format!("{error:?}")))?;

        for item in rest {
            builder
                .add_recipient::<FeeError>(
                    item.desc_hash,
                    keys.issuance_address(),
                    NoteValue::from_raw(item.amount),
                    item.first_issuance,
                    OsRng,
                )
                .map_err(|error| build_error("issuance action")(format!("{error:?}")))?;
        }

        for item in items.iter().filter(|item| item.finalize) {
            builder
                .finalize_asset::<FeeError>(&item.desc_hash)
                .map_err(|error| build_error("finalization")(format!("{error:?}")))?;
        }

        // The builder requires at least one ZSA action to derive rho; a
        // zero-value ZEC output is the reference workaround (tx_tool does
        // the same — custom assets cannot pad output-only bundles).
        builder
            .add_ironwood_output::<FeeError>(
                Some(keys.orchard_ovk()),
                keys.default_address(),
                Zatoshis::ZERO,
                AssetBase::zatoshi(),
                MemoBytes::empty(),
            )
            .map_err(|error| build_error("padding output")(format!("{error:?}")))?;

        // Zero fee: the regtest accepts it and the issuer wallet holds no
        // ZEC inputs to pay one (mirrors the tx_tool's non-standard rule).
        let fee_rule = FeeRule::non_standard(Zatoshis::ZERO, 20, 150, 34, 0)
            .expect("static fee-rule parameters are valid");
        let prover =
            LocalTxProver::with_default_location().ok_or_else(|| ChainError::Unavailable {
                reason: "Zcash Sapling parameters not found; run the fetch-params step in \
                         docs/SETUP.md"
                    .to_owned(),
            })?;

        let tx = builder
            .build(
                &TransparentSigningSet::new(),
                &[],
                &[],
                OsRng,
                &prover,
                &prover,
                &fee_rule,
                |asset_base| {
                    items
                        .iter()
                        .any(|item| item.first_issuance && asset_base == &item.asset)
                },
            )
            .map_err(|error| build_error("build")(format!("{error:?}")))?
            .transaction()
            .clone();
        Ok(tx)
    }

    /// Mine a block containing `transaction` and confirm it landed.
    ///
    /// On a shared network (the public ZSA testnet) another producer can
    /// win the same height, orphaning our block — so tip advancement alone
    /// is not proof of inclusion; the transaction itself is checked last.
    async fn mine(&self, transaction: Transaction) -> Result<(), ChainError> {
        let mut display_txid = *transaction.txid().as_ref();
        display_txid.reverse();
        let display_txid = hex::encode(display_txid);

        let template = self.rpc.block_template().await?;
        let block_height = template.height;
        let block_hex = block::assemble_block_hex(template, vec![transaction])?;

        let verdict = match self.rpc.submit_block(block_hex).await {
            Ok(verdict) => verdict,
            Err(ChainError::Rejected { reason }) if committed_before_error(&reason) => {
                tracing::warn!(%reason, "the node committed the block but did not announce it");
                None
            }
            Err(error) => return Err(error),
        };
        // Whatever the verdict, the next read asks the node again.
        self.mark_index_stale();
        if let Some(text) = &verdict {
            tracing::debug!(verdict = %text, "submitblock returned a verdict string");
            // A verdict is the node's answer, not a hint: anything other
            // than "duplicate" / "inconclusive" is a rejection, and waiting
            // 10 s for a tip that will never advance only held the relay
            // lock for whoever came next.
            if text != "duplicate" && text != "inconclusive" {
                return Err(ChainError::Rejected {
                    reason: format!("block at height {block_height} rejected by the node: {text}"),
                });
            }
        }

        // Zebra validates submitted blocks asynchronously, and its
        // `getblockchaininfo.blocks` lags behind the best tip — the reliable
        // acceptance signal (used by the tx_tool as well) is the next block
        // template targeting a greater height.
        let mut advanced = false;
        for _ in 0..40 {
            let next_height = self.rpc.block_template().await?.height;
            if next_height > block_height {
                advanced = true;
                // A read may have synced while the node was still
                // validating: it must not stand for the block that landed.
                self.mark_index_stale();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        if !advanced {
            return Err(ChainError::Rejected {
                reason: format!(
                    "block at height {block_height} was not accepted within 10s{}",
                    verdict
                        .map(|reason| format!(" (node said: {reason})"))
                        .unwrap_or_default()
                ),
            });
        }

        // The chain moved — but did it move with OUR block? Confirm the
        // node knows the transaction (chain or mempool).
        match self.rpc.raw_transaction(&display_txid).await {
            Ok(_) => Ok(()),
            Err(_) => Err(ChainError::Rejected {
                reason: format!(
                    "transaction {display_txid} did not land: a competing block likely won \
                     height {block_height}; retry the operation"
                ),
            }),
        }
    }

    /// Lock the wallet cache, bring it to the chain tip incrementally, and
    /// return the guard. Rebuilds from scratch when the chain was reset or
    /// reorged under the cache (routine on the ephemeral regtest).
    async fn synced_wallet(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<WalletCache>>, ChainError> {
        let mut guard = self.wallet_cache.lock().await;
        let tip = self.chain_info_inner().await?.tip_height;

        // Validate the cached position against the live chain.
        let valid = match guard.as_ref() {
            Some(cache) if cache.tip_height == 0 => true,
            Some(cache) if cache.tip_height <= tip => {
                self.rpc.block_summary(cache.tip_height).await?.hash == cache.tip_hash
            }
            Some(_) => false, // chain shrank: definite reset
            None => false,
        };
        if !valid {
            *guard = Some(WalletCache {
                wallet: HotWallet::new(&self.keys),
                tip_height: self.scan_start_height.saturating_sub(1),
                tip_hash: String::new(),
            });
        }

        let cache = guard.as_mut().expect("wallet cache initialized above");
        if cache.tip_height < tip {
            let from = cache.tip_height + 1;
            scan::for_each_transaction_in(&self.rpc, from, tip, |_, tx| {
                cache.wallet.process_transaction(tx)
            })
            .await?;
            cache.tip_height = tip;
            cache.tip_hash = self.rpc.block_summary(tip).await?.hash;
        }
        Ok(guard)
    }

    /// Resolve a domain recipient to an Orchard address.
    fn resolve_recipient(
        &self,
        wallet: &HotWallet,
        recipient: &Recipient,
    ) -> Result<Address, ChainError> {
        match recipient {
            Recipient::Internal { account } => {
                wallet
                    .account_address(*account)
                    .ok_or_else(|| ChainError::InvalidRecipient {
                        reason: format!(
                            "internal account {account} is not tracked (0..{TRACKED_ACCOUNTS})"
                        ),
                    })
            }
            Recipient::External { address } => parse_orchard_address(address),
        }
    }

    /// Build a vZSA transaction spending `inputs`, sending `amount` of `asset`
    /// to `recipient`, returning change to `change_address`. When `burn` is
    /// true the amount is destroyed instead of sent. CPU-heavy — call
    /// inside `spawn_blocking`.
    #[allow(clippy::too_many_arguments)]
    fn build_spend_transaction(
        keys: &IssuerKeys,
        target_height: u32,
        anchor: Anchor,
        inputs: Vec<(orchard::keys::SpendingKey, Note, MerklePath)>,
        total_inputs: u64,
        amount: u64,
        asset: AssetBase,
        recipient: Option<Address>,
        change_address: Address,
    ) -> Result<Transaction, ChainError> {
        let stage_error = |stage: &str, error: String| ChainError::Rejected {
            reason: format!("spend transaction {stage} failed: {error}"),
        };

        let mut builder = Builder::new(
            REGTEST_NETWORK,
            target_height.into(),
            BuildConfig::Standard {
                sapling_anchor: None,
                orchard_anchor: None,
                // vZSA carries the ZSA bundle in the Ironwood slot.
                ironwood_anchor: Some(anchor),
                orchard_padding: BundlePadding::DEFAULT,
                ironwood_padding: BundlePadding::DEFAULT,
            },
        );

        let mut spend_auth_keys: Vec<SpendAuthorizingKey> = Vec::new();
        for (spending_key, note, merkle_path) in inputs {
            builder
                .add_ironwood_spend::<FeeError>((&spending_key).into(), note, merkle_path)
                .map_err(|error| stage_error("spend", format!("{error:?}")))?;
            spend_auth_keys.push(SpendAuthorizingKey::from(&spending_key));
        }

        match recipient {
            Some(recipient) => {
                builder
                    .add_ironwood_output::<FeeError>(
                        Some(keys.orchard_ovk()),
                        recipient,
                        output_value(amount)?,
                        asset,
                        MemoBytes::empty(),
                    )
                    .map_err(|error| stage_error("output", format!("{error:?}")))?;
            }
            None => {
                builder
                    .add_burn::<FeeError>(amount, asset)
                    .map_err(|error| stage_error("burn", format!("{error:?}")))?;
            }
        }

        let change = total_inputs - amount;
        if change > 0 {
            builder
                .add_ironwood_output::<FeeError>(
                    Some(keys.orchard_ovk()),
                    change_address,
                    output_value(change)?,
                    asset,
                    MemoBytes::empty(),
                )
                .map_err(|error| stage_error("change output", format!("{error:?}")))?;
        }

        let fee_rule = FeeRule::non_standard(Zatoshis::ZERO, 20, 150, 34, 0)
            .expect("static fee-rule parameters are valid");
        let prover =
            LocalTxProver::with_default_location().ok_or_else(|| ChainError::Unavailable {
                reason: "Zcash Sapling parameters not found; run the fetch-params step in \
                         docs/SETUP.md"
                    .to_owned(),
            })?;

        let tx = builder
            .build(
                &TransparentSigningSet::new(),
                &[],
                &spend_auth_keys,
                OsRng,
                &prover,
                &prover,
                &fee_rule,
                |_| false,
            )
            .map_err(|error| stage_error("build", format!("{error:?}")))?
            .transaction()
            .clone();
        Ok(tx)
    }

    /// Shared transfer/burn path: rescan, select, build, mine.
    async fn spend(
        &self,
        asset_id: AssetId,
        amount: u64,
        recipient: Option<&Recipient>,
    ) -> Result<TxId, ChainError> {
        let asset = Option::<AssetBase>::from(AssetBase::from_bytes(asset_id.as_bytes()))
            .ok_or(ChainError::UnknownAsset(asset_id))?;

        let guard = self.synced_wallet().await?;
        let cache = guard.as_ref().expect("wallet cache synced");
        let recipient_address = recipient
            .map(|recipient| self.resolve_recipient(&cache.wallet, recipient))
            .transpose()?;
        let SelectedInputs { inputs, total } = cache.wallet.select_inputs(0, asset, amount)?;
        let anchor = cache.wallet.anchor()?;
        drop(guard);
        let change_address = self.keys.default_address();

        let target_height = self.rpc.block_template().await?.height;
        let keys = self.keys.clone();
        let transaction = tokio::task::spawn_blocking(move || {
            Self::build_spend_transaction(
                &keys,
                target_height,
                anchor,
                inputs,
                total,
                amount,
                asset,
                recipient_address,
                change_address,
            )
        })
        .await
        .map_err(|error| ChainError::Unavailable {
            reason: format!("spend build task failed: {error}"),
        })??;

        let mut txid = *transaction.txid().as_ref();
        txid.reverse();
        self.mine(transaction).await?;
        Ok(TxId::from_bytes(txid))
    }

    async fn chain_info_inner(&self) -> Result<ChainInfo, ChainError> {
        // The block template targets tip + 1 and, unlike
        // `getblockchaininfo.blocks`, tracks the best tip without lag —
        // scans must see just-mined blocks immediately.
        let next_height = self.rpc.block_template().await?.height;
        Ok(ChainInfo {
            network: self.network_label.clone(),
            tip_height: u64::from(next_height.saturating_sub(1)),
        })
    }
}

#[async_trait]
impl ChainBackend for OrchardZsaBackend {
    async fn chain_info(&self) -> Result<ChainInfo, ChainError> {
        const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(2);
        let cached = self
            .chain_info_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some((at, info)) = cached
            && at.elapsed() < FRESH_FOR
        {
            return Ok(info);
        }
        let info = self.chain_info_inner().await?;
        *self
            .chain_info_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((std::time::Instant::now(), info.clone()));
        Ok(info)
    }

    async fn issue(&self, request: IssuanceRequest) -> Result<IssuanceReceipt, ChainError> {
        let mut receipts = self.issue_batch(vec![request]).await?;
        Ok(receipts.remove(0))
    }

    async fn issue_batch(
        &self,
        requests: Vec<IssuanceRequest>,
    ) -> Result<Vec<IssuanceReceipt>, ChainError> {
        cachet_domain::asset::validate_issuance_batch(&requests).map_err(|error| {
            ChainError::Rejected {
                reason: error.to_string(),
            }
        })?;

        // Preflight every item against current chain state: distinguishes
        // first issuance from reissuance, and rejects the whole batch on a
        // finalized asset instead of a node-level rejection (the bundle is
        // one transaction — all or nothing).
        let info = self.chain_info_inner().await?;
        let mut items = Vec::with_capacity(requests.len());
        for request in &requests {
            let desc_hash = Self::desc_hash(request.description.as_str());
            let asset = self.asset_for_desc_hash(desc_hash);
            let scanned =
                scan::scan_asset(&self.rpc, self.scan_start_height, info.tip_height, asset).await?;
            if scanned.finalized {
                return Err(ChainError::AssetFinalized(AssetId::from_bytes(
                    asset.to_bytes(),
                )));
            }
            items.push(BatchIssueItem {
                desc_hash,
                amount: request.amount,
                finalize: request.finalize,
                first_issuance: !scanned.seen,
                asset,
            });
        }

        let target_height = self.rpc.block_template().await?.height;
        let keys = self.keys.clone();
        let (transaction, items) = tokio::task::spawn_blocking(move || {
            Self::build_issue_transaction(&keys, target_height, &items)
                .map(|transaction| (transaction, items))
        })
        .await
        .map_err(|error| ChainError::Unavailable {
            reason: format!("issuance build task failed: {error}"),
        })??;

        // Store txid bytes in big-endian display order so the API's hex
        // matches what explorers and the tx_tool logs show.
        let mut txid = *transaction.txid().as_ref();
        txid.reverse();
        self.mine(transaction).await?;
        let txid = TxId::from_bytes(txid);

        // Journal the descriptions (issuer-local; the chain only stores
        // hashes). Best-effort: a journal failure must not fail issuance.
        if let Some(index) = &self.index {
            for (request, item) in requests.iter().zip(&items) {
                if let Err(error) = index
                    .record_description(
                        AssetId::from_bytes(item.asset.to_bytes()),
                        request.description.as_str(),
                    )
                    .await
                {
                    tracing::warn!(%error, "failed to journal asset description");
                }
            }
        }

        for item in &items {
            tracing::info!(
                asset = %hex::encode(item.asset.to_bytes()),
                amount = item.amount,
                finalize = item.finalize,
                first_issuance = item.first_issuance,
                "issued asset on {}",
                self.network_label
            );
        }
        Ok(items
            .iter()
            .map(|item| IssuanceReceipt {
                txid,
                asset_id: AssetId::from_bytes(item.asset.to_bytes()),
            })
            .collect())
    }

    async fn relay(&self, tx_bytes: Vec<u8>) -> Result<crate::RelayReceipt, ChainError> {
        use zcash_protocol::consensus::BranchId;

        let transaction =
            Transaction::read(tx_bytes.as_slice(), BranchId::NuZsa).map_err(|error| {
                ChainError::Rejected {
                    reason: format!("not a valid vZSA transaction: {error}"),
                }
            })?;
        // ZSA relay only: a transaction must carry an issuance bundle or a
        // ZSA bundle (shielded transfer/burn; vZSA puts it in the Ironwood
        // slot). General broadcast is out of scope for a public instance.
        let zsa_bundle = transaction
            .ironwood_bundle()
            .is_some_and(|bundle| bundle.bundle_version() == orchard::bundle::BundleVersion::zsa());
        if transaction.issue_bundle().is_none() && !zsa_bundle {
            return Err(ChainError::Rejected {
                reason: "only issuance and shielded transfer/burn transactions are relayed"
                    .to_owned(),
            });
        }

        // Public facts for the receipt: the asset ids the issuance bundle
        // mints (derived exactly as the scanner derives them).
        let issued_assets = transaction
            .issue_bundle()
            .map(|bundle| {
                bundle
                    .actions()
                    .iter()
                    .map(|action| {
                        let asset = AssetBase::custom(&OrchardAssetId::new_v0(
                            bundle.ik(),
                            action.asset_desc_hash(),
                        ));
                        AssetId::from_bytes(asset.to_bytes())
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut txid = *transaction.txid().as_ref();
        txid.reverse();

        // One relay at a time: concurrent mines race for the template.
        let _guard = self.relay_lock.lock().await;
        self.mine(transaction).await?;
        tracing::info!(txid = %hex::encode(txid), "relayed a browser-built transaction");
        Ok(crate::RelayReceipt {
            txid: TxId::from_bytes(txid),
            issued_assets,
        })
    }

    async fn raw_transactions(
        &self,
        start_height: u64,
        limit: u64,
    ) -> Result<RawBlocks, ChainError> {
        // Bounded pages: browser wallets iterate until the tip.
        let limit = limit.clamp(1, 100);
        // The tip as read in the last two seconds (`chain_info`), not a
        // block template per page: a wallet pages through the chain, and
        // each page used to cost the node a `getblocktemplate`. A tip that
        // old is never above the real one except across a reset or a
        // shortening reorg, which the next read sees: until then a page may
        // end a block or two early (wallets page on to the tip they are
        // given), and the cutoff below sits lower, never higher, than the
        // fresh one would, so no block within the reorg margin is cached.
        let tip_height = self.chain_info().await?.tip_height;
        self.clear_block_cache_on_reset(tip_height).await;

        let cache_cutoff = tip_height.saturating_sub(REORG_MARGIN);
        let mut blocks = Vec::new();
        let mut page_bytes = 0usize;
        let mut height = start_height.max(1);
        while height <= tip_height
            && (blocks.len() as u64) < limit
            && (blocks.is_empty() || page_bytes < RAW_PAGE_BYTES)
        {
            let cached = if height <= cache_cutoff {
                self.block_cache.read().await.blocks.get(&height).cloned()
            } else {
                None
            };
            let txs = match cached {
                Some(txs) => txs,
                None => {
                    let txs = self.fetch_block(height).await?;
                    if height <= cache_cutoff {
                        self.block_cache.write().await.insert(height, txs.clone());
                    }
                    txs
                }
            };
            page_bytes += txs.iter().map(String::len).sum::<usize>();
            blocks.push(RawBlock { height, txs });
            height += 1;
        }
        Ok(RawBlocks { tip_height, blocks })
    }

    async fn resolve_description(
        &self,
        asset_id: AssetId,
        description: &str,
    ) -> Result<(), ChainError> {
        if description.is_empty() {
            return Err(ChainError::Rejected {
                reason: "description must not be empty".to_owned(),
            });
        }
        let Some(index) = &self.index else {
            return Err(ChainError::Unavailable {
                reason: "description resolution requires the registry index; connect Postgres"
                    .to_owned(),
            });
        };
        self.sync_index(index).await?;

        let map_index_error = |error: cachet_index::IndexError| ChainError::Unavailable {
            reason: format!("asset index: {error}"),
        };
        // Without an indexed issuance we don't know the asset's on-chain
        // commitment, so there is nothing to verify against.
        let expected = index
            .asset_desc_hash(asset_id)
            .await
            .map_err(map_index_error)?
            .ok_or(ChainError::UnknownAsset(asset_id))?;
        if Self::desc_hash(description) != expected {
            return Err(ChainError::Rejected {
                reason: "description does not hash to the on-chain commitment (ZIP 227)".to_owned(),
            });
        }
        index
            .record_description(asset_id, description)
            .await
            .map_err(map_index_error)?;
        tracing::info!(asset = %asset_id, "description resolved by preimage verification");
        Ok(())
    }

    async fn asset_state(&self, asset_id: AssetId) -> Result<AssetSummary, ChainError> {
        // Not every 32-byte string is a valid Pallas point; treat undecodable
        // ids as unknown assets rather than validation errors.
        let asset = Option::<AssetBase>::from(AssetBase::from_bytes(asset_id.as_bytes()))
            .ok_or(ChainError::UnknownAsset(asset_id))?;

        // Served from the index when available: a full chain scan per
        // lookup is prohibitive against the remote public testnet.
        if let Some(index) = &self.index {
            self.sync_index_for_read(index).await?;
            return match index.get_asset(asset_id).await {
                Ok(Some(summary)) => Ok(summary),
                Ok(None) => Err(ChainError::UnknownAsset(asset_id)),
                Err(error) => Err(ChainError::Unavailable {
                    reason: format!("asset index: {error}"),
                }),
            };
        }

        // Scan fallback: authoritative, description unknown (the chain
        // carries only the description hash).
        let info = self.chain_info_inner().await?;
        let scanned =
            scan::scan_asset(&self.rpc, self.scan_start_height, info.tip_height, asset).await?;
        if !scanned.seen {
            return Err(ChainError::UnknownAsset(asset_id));
        }
        Ok(AssetSummary {
            asset_id,
            description: None,
            issuer: scanned.issuer_ik.map(hex::encode),
            total_supply: scanned.total_supply(),
            finalized: scanned.finalized,
            last_height: None,
        })
    }

    async fn list_assets(&self) -> Result<Vec<AssetSummary>, ChainError> {
        if let Some(index) = &self.index {
            self.sync_index_for_read(index).await?;
            return index.list().await.map_err(|error| ChainError::Unavailable {
                reason: format!("asset index: {error}"),
            });
        }

        // Scan-only fallback: authoritative, descriptions unknown (the
        // chain carries only description hashes).
        let info = self.chain_info_inner().await?;
        let mut assets =
            scan::scan_all_assets(&self.rpc, self.scan_start_height, info.tip_height).await?;
        assets.reverse(); // newest first
        Ok(assets
            .into_iter()
            .map(|(asset_id, state)| AssetSummary {
                asset_id: AssetId::from_bytes(asset_id),
                description: None,
                issuer: state.issuer_ik.map(hex::encode),
                total_supply: state.total_supply(),
                finalized: state.finalized,
                last_height: None,
            })
            .collect())
    }

    async fn list_assets_page(
        &self,
        query: &cachet_domain::AssetListQuery,
    ) -> Result<cachet_domain::AssetListPage, ChainError> {
        if let Some(index) = &self.index {
            self.sync_index_for_read(index).await?;
            return index
                .list_page(query)
                .await
                .map_err(|error| ChainError::Unavailable {
                    reason: format!("asset index: {error}"),
                });
        }
        // Scan-only fallback: no database to ask, cut the scan here.
        Ok(query.apply(self.list_assets().await?))
    }

    async fn kept_off_chain(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<(AssetId, String)>, usize), ChainError> {
        let Some(index) = &self.index else {
            return Ok((Vec::new(), 0));
        };
        // "Not on chain" is only true of an index that is at the tip.
        self.sync_index_for_read(index).await?;
        index
            .kept_off_chain(limit, offset)
            .await
            .map_err(|error| ChainError::Unavailable {
                reason: format!("asset index: {error}"),
            })
    }

    async fn recent_anchors(
        &self,
    ) -> Result<Option<std::sync::Arc<crate::RecentAnchors>>, ChainError> {
        // Blocks come minutes apart: every board read in a few seconds
        // shares one answer, and a refresh asks only for the new blocks.
        const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(10);
        let mut cache = self.anchor_cache.lock().await;
        let stale = self
            .anchors_stale
            .swap(false, std::sync::atomic::Ordering::SeqCst);
        if !stale && cache.checked_at.is_some_and(|at| at.elapsed() < FRESH_FOR) {
            return Ok(cache.answer.clone());
        }
        let tip = self.chain_info_inner().await?.tip_height;
        let low = tip.saturating_sub(crate::ANCHOR_WINDOW - 1);
        let tip_block = self.rpc.block_summary(tip).await?;
        // A different block at a height already read: a reorg or a reset.
        // Read the window again rather than reason about where it forked.
        if cache
            .roots
            .get(&tip)
            .is_some_and(|(hash, _)| *hash != tip_block.hash)
            || cache.roots.keys().next_back().is_some_and(|top| *top > tip)
        {
            cache.roots.clear();
        }
        cache.roots.retain(|height, _| *height >= low);
        for height in low..=tip {
            if cache.roots.contains_key(&height) {
                continue;
            }
            let block = if height == tip {
                tip_block.clone()
            } else {
                self.rpc.block_summary(height).await?
            };
            // Blocks before Orchard activates carry no root: nothing to
            // build on there.
            let root = block
                .final_orchard_root
                .as_deref()
                .and_then(|hex_root| hex::decode(hex_root).ok())
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok());
            cache.roots.insert(height, (block.hash, root));
        }
        // A node that reports no Orchard root at all (another version, or a
        // chain before Orchard) says nothing to check offers against.
        if cache.roots.values().all(|(_, root)| root.is_none()) {
            cache.answer = None;
            cache.checked_at = Some(std::time::Instant::now());
            return Ok(None);
        }
        let answer = std::sync::Arc::new(crate::RecentAnchors::new(
            tip,
            cache
                .roots
                .iter()
                .filter_map(|(height, (_, root))| root.map(|root| (*height, root))),
        ));
        cache.answer = Some(answer.clone());
        cache.checked_at = Some(std::time::Instant::now());
        Ok(Some(answer))
    }

    async fn orchard_tree_state(&self) -> Result<Option<crate::OrchardTreeState>, ChainError> {
        // The tip as read in the last two seconds, not a block template per
        // request (every new browser wallet asks): the tree is read at that
        // height and reported with it, so a wallet born on it scans on from
        // the very block after, whichever tip it is. A tip read before a
        // reset can name a height the node no longer has: that request
        // fails, and the next read, two seconds on, has the new tip.
        let tip = self.chain_info().await?.tip_height;
        let state = self.rpc.tree_state(tip).await?;
        Ok(Some(crate::OrchardTreeState {
            height: state.height,
            final_state: state.orchard.commitments.final_state,
            final_root: state.orchard.commitments.final_root,
        }))
    }

    async fn refresh_anchors(&self) {
        self.anchors_stale
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    async fn kept_description(&self, asset_id: AssetId) -> Result<Option<String>, ChainError> {
        let Some(index) = &self.index else {
            return Ok(None);
        };
        self.sync_index_for_read(index).await?;
        index
            .kept_description(asset_id)
            .await
            .map_err(|error| ChainError::Unavailable {
                reason: format!("asset index: {error}"),
            })
    }

    async fn collections(&self) -> Result<Vec<cachet_domain::CollectionSummary>, ChainError> {
        if let Some(index) = &self.index {
            self.sync_index_for_read(index).await?;
            return index
                .collections()
                .await
                .map_err(|error| ChainError::Unavailable {
                    reason: format!("asset index: {error}"),
                });
        }

        // Scan-only fallback: group the fold by issuer, largest first.
        let info = self.chain_info_inner().await?;
        let assets =
            scan::scan_all_assets(&self.rpc, self.scan_start_height, info.tip_height).await?;
        let mut by_issuer: std::collections::BTreeMap<String, cachet_domain::CollectionSummary> =
            Default::default();
        for (_, state) in assets {
            let Some(issuer) = state.issuer_ik.map(hex::encode) else {
                continue; // burn-only sighting: issuer unknown
            };
            let entry =
                by_issuer
                    .entry(issuer.clone())
                    .or_insert(cachet_domain::CollectionSummary {
                        issuer,
                        asset_count: 0,
                        total_supply: 0,
                        finalized_count: 0,
                    });
            entry.asset_count += 1;
            entry.total_supply += state.total_supply();
            entry.finalized_count += u64::from(state.finalized);
        }
        let mut collections: Vec<_> = by_issuer.into_values().collect();
        collections.sort_by_key(|collection| std::cmp::Reverse(collection.asset_count));
        Ok(collections)
    }

    async fn wallet_balances(&self) -> Result<Vec<AccountBalances>, ChainError> {
        let guard = self.synced_wallet().await?;
        let cache = guard.as_ref().expect("wallet cache synced");
        Ok(cache
            .wallet
            .balances_by_account()
            .into_iter()
            .map(|(account, holdings)| AccountBalances {
                account,
                holdings: holdings
                    .into_iter()
                    .map(|(asset_id, amount)| Holding {
                        asset_id: AssetId::from_bytes(asset_id),
                        amount,
                    })
                    .collect(),
            })
            .collect())
    }

    async fn decode_transaction(
        &self,
        txid: TxId,
    ) -> Result<cachet_domain::DecodedTransaction, ChainError> {
        let verbose = self.rpc.raw_transaction_verbose(&txid).await?;
        let bytes = hex::decode(&verbose.hex).map_err(|error| ChainError::Unavailable {
            reason: format!("node returned invalid tx hex for {txid}: {error}"),
        })?;
        let tx = Transaction::read(bytes.as_slice(), zcash_protocol::consensus::BranchId::NuZsa)
            .map_err(|error| ChainError::Unavailable {
                reason: format!("could not parse tx {txid}: {error}"),
            })?;
        let height = verbose.height.and_then(|height| u64::try_from(height).ok());
        Ok(decode::decode(&tx, height, verbose.version.unwrap_or(0)))
    }

    async fn asset_events(&self, asset_id: AssetId) -> Result<Vec<AssetEvent>, ChainError> {
        if let Some(index) = &self.index {
            self.sync_index_for_read(index).await?;
            return index
                .events(asset_id)
                .await
                .map_err(|error| ChainError::Unavailable {
                    reason: format!("asset index: {error}"),
                });
        }

        // Scan fallback: fold the chain and keep this asset's events.
        let info = self.chain_info_inner().await?;
        let mut fold = scan::AssetFold::default();
        scan::for_each_transaction_in(
            &self.rpc,
            self.scan_start_height,
            info.tip_height,
            |height, tx| {
                fold.fold(height, tx);
                Ok(())
            },
        )
        .await?;
        Ok(fold
            .take_events()
            .into_iter()
            .filter(|event| event.asset_id == *asset_id.as_bytes())
            .map(|event| AssetEvent {
                asset_id,
                height: event.height,
                txid: TxId::from_bytes(event.txid),
                kind: event.kind,
                amount: event.amount,
            })
            .collect())
    }

    async fn transfer(&self, request: TransferRequest) -> Result<TxId, ChainError> {
        let txid = self
            .spend(request.asset_id, request.amount, Some(&request.recipient))
            .await?;
        tracing::info!(
            asset = %request.asset_id,
            amount = request.amount,
            "transferred asset on {}",
            self.network_label
        );
        Ok(txid)
    }

    async fn burn(&self, request: BurnRequest) -> Result<TxId, ChainError> {
        let txid = self.spend(request.asset_id, request.amount, None).await?;
        tracing::info!(
            asset = %request.asset_id,
            amount = request.amount,
            "burned asset units on {}",
            self.network_label
        );
        Ok(txid)
    }
}

/// Whether a `submitblock` error came after the node committed the block.
///
/// Zebra commits a submitted block, then queues it for its gossip task to
/// announce to peers, and answers an RPC error if that queue is full
/// (zebra-rpc `submit_block`: "failed to send mined block to gossip task").
/// Seen on the public ZSA testnet: the block was in the chain, but the relay
/// reported the mint as rejected. `mine` still checks that the chain moved
/// and that it holds the transaction.
fn committed_before_error(reason: &str) -> bool {
    reason.contains("failed to send mined block to gossip task")
}

/// The value of one Orchard output, as the transaction builder takes it.
///
/// The vendored builder takes every output value as `Zatoshis`, capped at
/// ZEC's MAX_MONEY (21e6 × 1e8), while a ZSA note can carry any u64. An
/// amount (or change) above the cap used to panic the build; it is refused
/// with the reason instead, before any proving.
fn output_value(units: u64) -> Result<Zatoshis, ChainError> {
    Zatoshis::from_u64(units).map_err(|_| ChainError::Rejected {
        reason: "this build can spend at most 2,100,000,000,000,000 units of an asset per \
                 output; amounts above that are a known limit of the transaction builder"
            .to_owned(),
    })
}

/// Decode a recipient string into an Orchard address.
///
/// Accepts a unified address carrying an Orchard receiver (the standard
/// interchange format on ZSA networks) on any network — the node is the
/// authority on network validity, and regtest/testnet HRPs vary across the
/// ZSA deployments.
fn parse_orchard_address(input: &str) -> Result<Address, ChainError> {
    use zcash_address::unified::{Container, Encoding, Receiver};

    let invalid = |reason: String| ChainError::InvalidRecipient { reason };

    let (_network, unified) = zcash_address::unified::Address::decode(input)
        .map_err(|error| invalid(format!("not a unified address: {error}")))?;

    let orchard_receiver = unified
        .items()
        .into_iter()
        .find_map(|receiver| match receiver {
            Receiver::Orchard(bytes) => Some(bytes),
            _ => None,
        })
        .ok_or_else(|| invalid("unified address has no Orchard receiver".to_owned()))?;

    Option::<Address>::from(Address::from_raw_address_bytes(&orchard_receiver))
        .ok_or_else(|| invalid("invalid Orchard receiver bytes".to_owned()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{BlockCache, block_cost, committed_before_error, output_value};

    /// A block of one transaction of `hex_len` hex characters.
    fn block(hex_len: usize) -> Arc<[String]> {
        Arc::from(vec!["0".repeat(hex_len)])
    }

    #[test]
    fn the_block_cache_keeps_to_its_budget_and_drops_the_oldest_first() {
        let cost = block_cost(&block(1_000));
        let mut cache = BlockCache::new(3 * cost);
        for height in 1..=3 {
            assert!(cache.insert(height, block(1_000)));
        }
        assert_eq!(cache.bytes, 3 * cost);
        // A newer block pushes out the oldest.
        assert!(cache.insert(4, block(1_000)));
        assert_eq!(cache.blocks.keys().copied().collect::<Vec<_>>(), [2, 3, 4]);
        assert_eq!(cache.bytes, 3 * cost);
        // An older one cannot push out newer ones: the warm-up stops there.
        assert!(!cache.has_room_for(1));
        assert!(!cache.insert(1, block(1_000)));
        assert!(cache.has_room_for(5));
        assert_eq!(cache.max_height, 4);
        // Stored again, a block is counted once.
        assert!(cache.insert(4, block(1_000)));
        assert_eq!(cache.bytes, 3 * cost);
        // A reset forgets everything but the budget.
        cache.clear();
        assert_eq!(
            (cache.blocks.len(), cache.bytes, cache.max_height),
            (0, 0, 0)
        );
        assert_eq!(cache.budget, 3 * cost);
        // Filled from the tip down, as the warm-up does: an older block is
        // fetched while one of the size held so far still fits.
        assert!(cache.insert(3, block(1_000)));
        assert!(cache.insert(2, block(1_000)));
        assert!(cache.has_room_for(1));
        assert!(cache.insert(1, block(1_000)));
        assert!(!cache.has_room_for(0), "full: the warm-up stops here");
    }

    #[test]
    fn a_block_larger_than_the_budget_is_never_kept() {
        let mut cache = BlockCache::new(block_cost(&block(1_000)));
        assert!(cache.insert(1, block(1_000)));
        assert!(!cache.insert(2, block(5_000)));
        assert_eq!(cache.blocks.keys().copied().collect::<Vec<_>>(), [1]);
        // A budget of zero caches nothing at all.
        let mut none = BlockCache::new(0);
        assert!(!none.has_room_for(1));
        assert!(!none.insert(1, block(0)));
    }

    #[test]
    fn outputs_above_the_builders_cap_are_refused_not_panicked_on() {
        use zcash_protocol::value::MAX_MONEY;
        assert_eq!(u64::from(output_value(MAX_MONEY).unwrap()), MAX_MONEY);
        let refused = output_value(MAX_MONEY + 1).unwrap_err().to_string();
        assert!(refused.contains("2,100,000,000,000,000"), "{refused}");
        assert!(output_value(u64::MAX).is_err());
    }

    #[test]
    fn a_block_committed_before_its_gossip_failed_is_not_a_rejection() {
        // The reason `rpc::call` built from the answer the public ZSA testnet
        // gave on 5 December 2026, for a block that was in the chain.
        let committed = r#"node rejected submitblock: {"code":0,"message":"failed to send mined block to gossip task: no available capacity"}"#;
        assert!(committed_before_error(committed));
        let invalid = r#"node rejected submitblock: {"code":-1,"message":"invalid block"}"#;
        assert!(!committed_before_error(invalid));
    }
}

//! Browser-side issuance for Cachet.
//!
//! Everything that touches key material happens HERE, inside the user's
//! browser: seed generation, ZIP-32 derivation, transaction building,
//! Halo2 proving and BIP-340 signing. The server only ever sees the final
//! signed bytes, which it relays to the chain — it can refuse to relay,
//! it can never spend, reissue or impersonate.
//!
//! Derivation mirrors `cachet-chain`'s issuer wallet (same paths, same
//! regtest coin type as the public ZSA testnet), so an asset minted in the
//! browser from a given phrase is byte-identical to one the server-side
//! signer would have produced.

use bip0039::Mnemonic;
use nonempty::NonEmpty;
use orchard::issuance::auth::{IssueAuthKey, IssueValidatingKey, ZSASchnorr};
use orchard::issuance::{IssueInfo, compute_asset_desc_hash};
use orchard::keys::{FullViewingKey, OutgoingViewingKey, Scope, SpendingKey};
use orchard::note::{AssetBase, AssetId as OrchardAssetId};
use orchard::value::NoteValue;
use orchard::{Address, Anchor};
use serde::Serialize;
use wasm_bindgen::prelude::*;
use zcash_primitives::transaction::builder::{BuildConfig, Builder, BundlePadding};
use zcash_primitives::transaction::fees::zip317::{FeeError, FeeRule};
use zcash_protocol::consensus::REGTEST_NETWORK;
use zcash_protocol::constants;
use zcash_protocol::memo::MemoBytes;
use zcash_protocol::value::Zatoshis;
use zcash_transparent::builder::TransparentSigningSet;
use zip32::AccountId;

// Threaded builds expose `initThreadPool` to JS: the worker calls it with
// `navigator.hardwareConcurrency` before proving, and rayon fans the
// Halo2 work out over shared-memory wasm threads.
#[cfg(all(feature = "threads", target_arch = "wasm32"))]
pub use wasm_bindgen_rayon::init_thread_pool;

/// Build (and cache, process-wide) the Orchard proving key so the next
/// `build_issuance_tx` skips its most expensive step. The worker calls
/// this off the critical path, while the user is still filling the form;
/// zcash_primitives' per-circuit-version cache keeps the key for every
/// later mint in the session.
#[wasm_bindgen]
pub fn prepare_proving() {
    let _ = zcash_primitives::transaction::builder::cached_orchard_proving_key(
        orchard::circuit::OrchardCircuitVersion::ZSA,
    );
}

/// Derived issuer identity (mirror of `cachet-chain`'s `IssuerKeys`).
struct Keys {
    seed: [u8; 64],
}

impl Keys {
    fn from_phrase(phrase: &str) -> Result<Self, JsError> {
        let mnemonic = <Mnemonic>::from_phrase(phrase)
            .map_err(|_| JsError::new("invalid BIP-39 seed phrase"))?;
        Ok(Self {
            seed: mnemonic.to_seed(""),
        })
    }

    fn issuance_key(&self) -> IssueAuthKey<ZSASchnorr> {
        IssueAuthKey::from_zip32_seed(self.seed.as_slice(), constants::regtest::COIN_TYPE, 0)
            .expect("issuance key derivation from a valid 64-byte seed cannot fail")
    }

    fn issuance_validating_key(&self) -> IssueValidatingKey<ZSASchnorr> {
        IssueValidatingKey::from(&self.issuance_key())
    }

    fn spending_key(&self) -> SpendingKey {
        self.account_key(0)
    }

    fn account_key(&self, account: u32) -> SpendingKey {
        SpendingKey::from_zip32_seed(
            self.seed.as_slice(),
            constants::regtest::COIN_TYPE,
            AccountId::try_from(account).expect("account indices here are far below 2^31"),
        )
        .expect("spending key derivation from a valid 64-byte seed cannot fail")
    }

    /// The one-off account of swap slot `slot` (see `SWAP_SLOTS`).
    fn swap_key(&self, slot: u32) -> SpendingKey {
        self.account_key(SWAP_ACCOUNT_BASE + slot)
    }

    /// Every account the browser wallet tracks: the main one and the slots.
    fn tracked_keys(&self) -> Vec<(u32, SpendingKey)> {
        std::iter::once((0, self.spending_key()))
            .chain((0..SWAP_SLOTS).map(|slot| (SWAP_ACCOUNT_BASE + slot, self.swap_key(slot))))
            .collect()
    }

    /// The wallet over every tracked account. Swap slots are funded only by
    /// this seed's own moves, so a scan tries their keys only where this
    /// wallet spends.
    fn hot_wallet(&self) -> HotWallet {
        let slots: Vec<u32> = (0..SWAP_SLOTS)
            .map(|slot| SWAP_ACCOUNT_BASE + slot)
            .collect();
        HotWallet::from_spending_keys(self.tracked_keys()).receiving_only_from_own_spends(&slots)
    }

    fn default_address(&self) -> Address {
        FullViewingKey::from(&self.spending_key()).address_at(0u32, Scope::External)
    }

    /// Where issued units land: public on chain, so never the address the
    /// wallet hands out (see `cachet_notes::ISSUANCE_DIVERSIFIER`).
    fn issuance_address(&self) -> Address {
        FullViewingKey::from(&self.spending_key())
            .address_at(cachet_notes::ISSUANCE_DIVERSIFIER, Scope::External)
    }

    fn orchard_ovk(&self) -> OutgoingViewingKey {
        FullViewingKey::from(&self.spending_key()).to_ovk(Scope::External)
    }

    fn asset_for(&self, description: &str) -> Result<AssetBase, JsError> {
        let hash = desc_hash(description)?;
        Ok(AssetBase::custom(&OrchardAssetId::new_v0(
            &self.issuance_validating_key(),
            &hash,
        )))
    }
}

/// Swap slots: one-off accounts an offer's units wait in. An offer hands
/// the taker its account's full viewing key, which shows everything the
/// account holds; a slot holds the offered note and nothing else, so the
/// main account's holdings stay private.
const SWAP_SLOTS: u32 = 4;

/// ZIP-32 account index of slot 0; far from the accounts a person uses.
const SWAP_ACCOUNT_BASE: u32 = 1000;

fn desc_hash(description: &str) -> Result<[u8; 32], JsError> {
    Ok(compute_asset_desc_hash(
        &NonEmpty::from_slice(description.as_bytes())
            .ok_or_else(|| JsError::new("description must not be empty"))?,
    ))
}

/// The transaction we build carries no Sapling components, so the Sapling
/// provers required by the builder's signature are never invoked. These
/// stubs make that explicit — reaching them is a bug.
struct NoSapling;

impl sapling_crypto::prover::SpendProver for NoSapling {
    type Proof = sapling_crypto::bundle::GrothProofBytes;

    fn prepare_circuit(
        _: sapling_crypto::ProofGenerationKey,
        _: sapling_crypto::Diversifier,
        _: sapling_crypto::Rseed,
        _: sapling_crypto::value::NoteValue,
        _: jubjub::Fr,
        _: sapling_crypto::value::ValueCommitTrapdoor,
        _: bls12_381::Scalar,
        _: sapling_crypto::MerklePath,
    ) -> Option<sapling_crypto::circuit::Spend> {
        unimplemented!("no sapling components in issuance transactions")
    }

    fn create_proof<R: rand_core_010::Rng>(
        &self,
        _: sapling_crypto::circuit::Spend,
        _: &mut R,
    ) -> Self::Proof {
        unimplemented!("no sapling components in issuance transactions")
    }

    fn encode_proof(proof: Self::Proof) -> sapling_crypto::bundle::GrothProofBytes {
        proof
    }
}

impl sapling_crypto::prover::OutputProver for NoSapling {
    type Proof = sapling_crypto::bundle::GrothProofBytes;

    fn prepare_circuit(
        _: &sapling_crypto::keys::EphemeralSecretKey,
        _: sapling_crypto::PaymentAddress,
        _: jubjub::Fr,
        _: sapling_crypto::value::NoteValue,
        _: sapling_crypto::value::ValueCommitTrapdoor,
    ) -> sapling_crypto::circuit::Output {
        unimplemented!("no sapling components in issuance transactions")
    }

    fn create_proof<R: rand_core_010::Rng>(
        &self,
        _: sapling_crypto::circuit::Output,
        _: &mut R,
    ) -> Self::Proof {
        unimplemented!("no sapling components in issuance transactions")
    }

    fn encode_proof(proof: Self::Proof) -> sapling_crypto::bundle::GrothProofBytes {
        proof
    }
}

/// Generate a fresh 24-word BIP-39 seed phrase. Called in the browser;
/// the phrase is displayed to the user and never leaves the page.
#[wasm_bindgen]
pub fn generate_seed_phrase() -> String {
    <Mnemonic>::generate(bip0039::Count::Words24).into_phrase()
}

#[derive(Serialize)]
struct IssuerInfo {
    /// Issuance validating key, ZIP 227 canonical encoding, hex.
    issuer: String,
    /// The asset id `description` would mint under this issuer.
    asset_id: String,
}

/// Derive the issuer identity a phrase produces, and the asset id a given
/// description would mint under it (ZIP 227: identity is derived, never
/// assigned).
#[wasm_bindgen]
pub fn issuer_info(seed_phrase: &str, description: &str) -> Result<JsValue, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let info = IssuerInfo {
        issuer: hex::encode(keys.issuance_validating_key().encode()),
        asset_id: hex::encode(keys.asset_for(description)?.to_bytes()),
    };
    Ok(serde_wasm_bindgen::to_value(&info)?)
}

/// Whether an issuance request is a seal of an existing asset with no new
/// units, refusing the combinations consensus or common sense rule out: a
/// zero amount that does not seal mints nothing, and a zero amount on a
/// first issuance would create an asset sealed at zero supply.
///
/// Plain `&str` errors so the rule is testable off wasm (building a
/// `JsError` on the host panics).
fn seal_only(amount: u64, finalize: bool, first_issuance: bool) -> Result<bool, &'static str> {
    if amount > 0 {
        return Ok(false);
    }
    if !finalize {
        return Err("an issuance of zero units must seal the supply, or it does nothing");
    }
    if first_issuance {
        return Err(
            "only an existing asset can be sealed without minting: this one has no supply yet",
        );
    }
    Ok(true)
}

/// Why an output above [`zcash_protocol::value::MAX_MONEY`] units is
/// refused. Plain `&str`, like [`seal_only`]'s errors, so it is testable
/// off wasm.
const OUTPUT_LIMIT: &str = "this build can spend at most 2,100,000,000,000,000 units of an asset \
                            per output; amounts above that are a known limit of the transaction \
                            builder";

/// The value of one Orchard output, as the transaction builder takes it.
///
/// The vendored builder takes every output value as `Zatoshis`, capped at
/// ZEC's MAX_MONEY (21e6 × 1e8), while a ZSA note can carry any u64. An
/// amount (or change) above the cap used to panic inside the engine, which
/// takes the browser's worker down with it; it is refused here instead,
/// before any proving.
fn output_value(units: u64) -> Result<Zatoshis, &'static str> {
    Zatoshis::from_u64(units).map_err(|_| OUTPUT_LIMIT)
}

#[derive(Serialize)]
struct BuiltTx {
    /// The complete signed vZSA transaction, hex-encoded, ready to relay.
    tx_hex: String,
    /// Transaction id, display byte order.
    txid: String,
    /// The minted asset's id.
    asset_id: String,
}

/// Build, prove and sign a complete issuance transaction in the browser.
///
/// Heavy: constructs the Halo2 proving key and proves the mandatory
/// Orchard action (~30-60s single-threaded). Run inside a Web Worker.
///
/// `first_issuance` and `target_height` come from the public chain API —
/// they are public facts, not secrets.
///
/// `amount == 0` seals an existing asset without minting more: the issue
/// action carries no note and sets `finalize`, which consensus accepts
/// (an action with no note is refused only when it does not finalize).
/// It must name an asset that already exists, and must finalize.
#[wasm_bindgen]
pub fn build_issuance_tx(
    seed_phrase: &str,
    description: &str,
    amount: u64,
    finalize: bool,
    first_issuance: bool,
    target_height: u32,
) -> Result<JsValue, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let asset_desc_hash = desc_hash(description)?;
    let asset = keys.asset_for(description)?;

    let build_error = |stage: &str, error: String| {
        JsError::new(&format!("issuance transaction {stage} failed: {error}"))
    };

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

    let seal_only = seal_only(amount, finalize, first_issuance).map_err(JsError::new)?;

    builder
        .init_issuance_bundle::<FeeError>(
            keys.issuance_key(),
            asset_desc_hash,
            // No note when sealing: orchard then builds an action that is
            // already finalized, so finalize_asset below is not needed.
            (!seal_only).then(|| IssueInfo {
                recipient: keys.issuance_address(),
                value: NoteValue::from_raw(amount),
            }),
            first_issuance,
            rand::rngs::OsRng,
        )
        .map_err(|e| build_error("issuance bundle", format!("{e:?}")))?;

    if finalize && !seal_only {
        builder
            .finalize_asset::<FeeError>(&asset_desc_hash)
            .map_err(|e| build_error("finalization", format!("{e:?}")))?;
    }

    // The builder requires at least one ZSA action to derive rho; a
    // zero-value ZEC output is the reference workaround.
    builder
        .add_ironwood_output::<FeeError>(
            Some(keys.orchard_ovk()),
            keys.default_address(),
            Zatoshis::ZERO,
            AssetBase::zatoshi(),
            MemoBytes::empty(),
        )
        .map_err(|e| build_error("padding output", format!("{e:?}")))?;

    // Zero fee: the public testnet accepts it, and a fresh browser issuer
    // holds no ZEC to pay one.
    let fee_rule = FeeRule::non_standard(Zatoshis::ZERO, 20, 150, 34, 0)
        .expect("static fee-rule parameters are valid");

    let tx = builder
        .build(
            &TransparentSigningSet::new(),
            &[],
            &[],
            rand::rngs::OsRng,
            &NoSapling,
            &NoSapling,
            &fee_rule,
            |asset_base| first_issuance && asset_base == &asset,
        )
        .map_err(|e| build_error("build", format!("{e:?}")))?
        .transaction()
        .clone();

    let mut tx_bytes = Vec::new();
    tx.write(&mut tx_bytes)
        .map_err(|e| build_error("serialization", e.to_string()))?;

    let mut txid = *tx.txid().as_ref();
    txid.reverse(); // display order, matching the API convention

    Ok(serde_wasm_bindgen::to_value(&BuiltTx {
        tx_hex: hex::encode(tx_bytes),
        txid: hex::encode(txid),
        asset_id: hex::encode(asset.to_bytes()),
    })?)
}

// ---------------------------------------------------------------------------
// Browser wallet: scan the public chain locally, spend what you hold.
//
// The page fetches raw blocks from the registry (public data, identical
// for every caller) and feeds them here; trial decryption, nullifier
// tracking and Merkle witnesses all happen inside the wasm module, so the
// server never learns which notes belong to this browser (PRIVACY.md).
// State lives in the worker's module instance and dies with the page.

use cachet_notes::HotWallet;
use zcash_protocol::consensus::BranchId;

struct BrowserWallet {
    /// Account-0 address bytes: identifies which seed this state belongs to.
    owner: [u8; 43],
    wallet: HotWallet,
    scanned_height: u64,
}

static WALLET: std::sync::Mutex<Option<BrowserWallet>> = std::sync::Mutex::new(None);

fn wallet_guard() -> std::sync::MutexGuard<'static, Option<BrowserWallet>> {
    WALLET
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Encode an Orchard address as a unified address (the format the console
/// and API use everywhere).
fn encode_unified(address: Address) -> Result<String, JsError> {
    use zcash_address::unified::{Encoding, Receiver};
    let unified = zcash_address::unified::Address::try_from_items(vec![Receiver::Orchard(
        address.to_raw_address_bytes(),
    )])
    .map_err(|error| JsError::new(&format!("could not encode address: {error}")))?;
    Ok(unified.encode(&zcash_protocol::consensus::NetworkType::Regtest))
}

/// Decode a unified address down to its Orchard receiver.
fn decode_unified(input: &str) -> Result<Address, JsError> {
    use zcash_address::unified::{Container, Encoding, Receiver};
    let (_network, unified) = zcash_address::unified::Address::decode(input.trim())
        .map_err(|error| JsError::new(&format!("not a unified address: {error}")))?;
    let orchard_receiver = unified
        .items()
        .into_iter()
        .find_map(|receiver| match receiver {
            Receiver::Orchard(bytes) => Some(bytes),
            _ => None,
        })
        .ok_or_else(|| JsError::new("unified address has no Orchard receiver"))?;
    Option::<Address>::from(Address::from_raw_address_bytes(&orchard_receiver))
        .ok_or_else(|| JsError::new("invalid Orchard receiver bytes"))
}

#[derive(Serialize)]
struct HoldingOut {
    asset_id: String,
    /// Decimal string: u64 would surface as BigInt in JS.
    amount: String,
}

#[derive(Serialize)]
struct SlotOut {
    slot: u32,
    holdings: Vec<HoldingOut>,
}

#[derive(Serialize)]
struct WalletState {
    /// This seed's account-0 receiving address (unified encoding), so the
    /// user can be paid.
    address: String,
    scanned_height: u32,
    holdings: Vec<HoldingOut>,
    /// Swap slots holding units (an offer waiting, or one to withdraw).
    swap_slots: Vec<SlotOut>,
}

fn holdings_out(holdings: Vec<([u8; 32], u64)>) -> Vec<HoldingOut> {
    holdings
        .into_iter()
        .map(|(asset, amount)| HoldingOut {
            asset_id: hex::encode(asset),
            amount: amount.to_string(),
        })
        .collect()
}

fn wallet_state(entry: &BrowserWallet, address: Address) -> Result<JsValue, JsError> {
    let by_account = entry.wallet.balances_by_account();
    let holdings = by_account
        .iter()
        .find(|(account, _)| *account == 0)
        .map(|(_, holdings)| holdings_out(holdings.clone()))
        .unwrap_or_default();
    let swap_slots = by_account
        .iter()
        .filter(|(account, holdings)| *account >= SWAP_ACCOUNT_BASE && !holdings.is_empty())
        .map(|(account, holdings)| SlotOut {
            slot: account - SWAP_ACCOUNT_BASE,
            holdings: holdings_out(holdings.clone()),
        })
        .collect();
    Ok(serde_wasm_bindgen::to_value(&WalletState {
        address: encode_unified(address)?,
        scanned_height: u32::try_from(entry.scanned_height).unwrap_or(u32::MAX),
        holdings,
        swap_slots,
    })?)
}

/// Start this seed's wallet after block `height`, from the Orchard tree the
/// registry reports there (`GET /api/v1/chain/orchard-tree`, zcashd's
/// `CommitmentTree` encoding in hex), checked against `final_root` when
/// given. For a seed created now, which can own nothing in an earlier
/// block: its first scan reads only the blocks that follow. A wallet this
/// seed already scanned further is left as it is.
#[wasm_bindgen]
pub fn wallet_start_after(
    seed_phrase: &str,
    height: u32,
    tree_state: &str,
    final_root: Option<String>,
) -> Result<JsValue, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let address = keys.default_address();
    let mut guard = wallet_guard();
    if let Some(entry) = guard.as_ref()
        && entry.owner == address.to_raw_address_bytes()
        && entry.scanned_height > 0
    {
        return wallet_state(entry, address);
    }
    let tree_state =
        hex::decode(tree_state).map_err(|_| JsError::new("the tree state is not hex"))?;
    let final_root = final_root
        .map(|root| {
            hex::decode(root)
                .ok()
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .ok_or_else(|| JsError::new("the tree root is not 32 bytes of hex"))
        })
        .transpose()?;
    let wallet = keys
        .hot_wallet()
        .starting_after(height, &tree_state, final_root)
        .map_err(|error| JsError::new(&format!("{error}")))?;
    let entry = BrowserWallet {
        owner: address.to_raw_address_bytes(),
        wallet,
        scanned_height: u64::from(height),
    };
    let state = wallet_state(&entry, address)?;
    *guard = Some(entry);
    Ok(state)
}

/// Reset the in-module wallet to a fresh state for this seed. Returns the
/// wallet state (empty, scanned_height 0).
#[wasm_bindgen]
pub fn wallet_reset(seed_phrase: &str) -> Result<JsValue, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let address = keys.default_address();
    let entry = BrowserWallet {
        owner: address.to_raw_address_bytes(),
        wallet: keys.hot_wallet(),
        scanned_height: 0,
    };
    let state = wallet_state(&entry, address)?;
    *wallet_guard() = Some(entry);
    Ok(state)
}

#[derive(serde::Deserialize)]
struct BlockIn {
    height: u64,
    txs: Vec<String>,
}

/// Feed a page of raw blocks (from `GET /api/v1/chain/transactions`) into
/// the wallet, in consensus order. Blocks must be contiguous and start at
/// `scanned_height + 1` — the note commitment tree is order-sensitive.
/// Returns the updated wallet state.
#[wasm_bindgen]
pub fn wallet_scan(seed_phrase: &str, blocks: JsValue) -> Result<JsValue, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let address = keys.default_address();
    let blocks: Vec<BlockIn> = serde_wasm_bindgen::from_value(blocks)?;

    let mut guard = wallet_guard();
    match guard.as_ref() {
        Some(entry) if entry.owner == address.to_raw_address_bytes() => {}
        _ => {
            *guard = Some(BrowserWallet {
                owner: address.to_raw_address_bytes(),
                wallet: keys.hot_wallet(),
                scanned_height: 0,
            });
        }
    }

    // Applying a block is all-or-nothing. The note commitment tree is
    // append-only and order-sensitive, so a failure PART-WAY through a
    // block would leave commitments in the tree while the height stayed
    // put — and the next scan, re-feeding that same block, would append
    // them a second time and silently corrupt the tree (wrong witnesses,
    // doomed spends). Two defenses:
    //   1. Decode every tx of a block BEFORE mutating anything, so a lying
    //      server's malformed hex (the realistic failure) is rejected with
    //      the tree untouched.
    //   2. If a decoded tx still fails to process mid-block, discard the
    //      whole wallet so the corrupt partial tree can never be reused;
    //      the next scan rebuilds cleanly from height 0.
    let entry = guard
        .as_mut()
        .expect("wallet present after the block above");
    let scan_result: Result<(), String> = (|| {
        for block in blocks {
            // Two scans of one page (two panels refreshing at once) must
            // not break the wallet: a block it already applied is skipped.
            if block.height <= entry.scanned_height {
                continue;
            }
            if block.height != entry.scanned_height + 1 {
                return Err(format!(
                    "blocks must be contiguous: expected height {}, got {}",
                    entry.scanned_height + 1,
                    block.height
                ));
            }
            // Phase 1: decode all — no mutation yet.
            let mut txs = Vec::with_capacity(block.txs.len());
            for tx_hex in &block.txs {
                let bytes =
                    hex::decode(tx_hex).map_err(|error| format!("invalid tx hex: {error}"))?;
                let tx = zcash_primitives::transaction::Transaction::read(
                    bytes.as_slice(),
                    BranchId::NuZsa,
                )
                .map_err(|error| format!("could not parse tx: {error}"))?;
                txs.push(tx);
            }
            // Phase 2: apply all. A failure here may leave the tree
            // partially mutated — the wallet is discarded below.
            for tx in &txs {
                entry
                    .wallet
                    .process_transaction(tx)
                    .map_err(|error| format!("scan failed: {error}"))?;
            }
            // Each block's final root stays an anchor this wallet can
            // witness against: a swap is built on the maker's anchor.
            entry
                .wallet
                .checkpoint(u32::try_from(block.height).map_err(|_| "height out of range")?);
            entry.scanned_height = block.height;
        }
        Ok(())
    })();

    match scan_result {
        Ok(()) => wallet_state(entry, address),
        Err(message) => {
            // Drop the possibly-corrupt wallet; the next scan rebuilds
            // cleanly from height 0.
            *guard = None;
            Err(JsError::new(&message))
        }
    }
}

/// Build, prove and sign a transfer (recipient given) or a burn
/// (recipient null) of `amount` units of `asset_id`, spending notes the
/// scanned wallet owns. Change returns to the wallet's own address.
///
/// `from_slot` spends from a swap slot instead of the main account: how an
/// offer is withdrawn (to the main address) or cancelled.
///
/// Heavy: Halo2 proving. Run inside the Web Worker, ideally after
/// `prepare_proving` has warmed the proving key.
#[wasm_bindgen]
pub fn build_spend_tx(
    seed_phrase: &str,
    asset_id: &str,
    amount: u64,
    recipient: Option<String>,
    target_height: u32,
    from_slot: Option<u32>,
) -> Result<JsValue, JsError> {
    if amount == 0 {
        return Err(JsError::new("amount must be positive"));
    }
    if from_slot.is_some_and(|slot| slot >= SWAP_SLOTS) {
        return Err(JsError::new("no such swap slot"));
    }
    let keys = Keys::from_phrase(seed_phrase)?;
    let own_address = keys.default_address();
    let account = from_slot.map_or(0, |slot| SWAP_ACCOUNT_BASE + slot);

    let asset_bytes: [u8; 32] = hex::decode(asset_id)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| JsError::new("asset id must be 32 bytes of hex"))?;
    let asset = Option::<AssetBase>::from(AssetBase::from_bytes(&asset_bytes))
        .ok_or_else(|| JsError::new("invalid asset id"))?;

    let recipient_address = recipient.as_deref().map(decode_unified).transpose()?;

    let build_error = |stage: &str, error: String| {
        JsError::new(&format!("spend transaction {stage} failed: {error}"))
    };

    // Select inputs and the anchor under the lock, then release it before
    // the long proving phase.
    let (inputs, total_inputs, anchor) = {
        let guard = wallet_guard();
        let entry = guard
            .as_ref()
            .filter(|entry| entry.owner == own_address.to_raw_address_bytes())
            .ok_or_else(|| JsError::new("wallet not scanned: scan the chain first"))?;
        let selected = entry
            .wallet
            .select_inputs(account, asset, amount)
            .map_err(|error| JsError::new(&format!("{error}")))?;
        let anchor = entry
            .wallet
            .anchor()
            .map_err(|error| JsError::new(&format!("{error}")))?;
        (selected.inputs, selected.total, anchor)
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

    let mut spend_auth_keys: Vec<orchard::keys::SpendAuthorizingKey> = Vec::new();
    for (spending_key, note, merkle_path) in inputs {
        builder
            .add_ironwood_spend::<FeeError>((&spending_key).into(), note, merkle_path)
            .map_err(|error| build_error("spend", format!("{error:?}")))?;
        spend_auth_keys.push(orchard::keys::SpendAuthorizingKey::from(&spending_key));
    }

    match recipient_address {
        Some(recipient) => {
            builder
                .add_ironwood_output::<FeeError>(
                    Some(keys.orchard_ovk()),
                    recipient,
                    output_value(amount).map_err(JsError::new)?,
                    asset,
                    MemoBytes::empty(),
                )
                .map_err(|error| build_error("output", format!("{error:?}")))?;
        }
        None => {
            builder
                .add_burn::<FeeError>(amount, asset)
                .map_err(|error| build_error("burn", format!("{error:?}")))?;
        }
    }

    let change = total_inputs - amount;
    if change > 0 {
        builder
            .add_ironwood_output::<FeeError>(
                Some(keys.orchard_ovk()),
                own_address,
                output_value(change).map_err(JsError::new)?,
                asset,
                MemoBytes::empty(),
            )
            .map_err(|error| build_error("change output", format!("{error:?}")))?;
    }

    let fee_rule = FeeRule::non_standard(Zatoshis::ZERO, 20, 150, 34, 0)
        .expect("static fee-rule parameters are valid");

    let tx = builder
        .build(
            &TransparentSigningSet::new(),
            &[],
            &spend_auth_keys,
            rand::rngs::OsRng,
            &NoSapling,
            &NoSapling,
            &fee_rule,
            |_| false,
        )
        .map_err(|error| build_error("build", format!("{error:?}")))?
        .transaction()
        .clone();

    let mut tx_bytes = Vec::new();
    tx.write(&mut tx_bytes)
        .map_err(|error| build_error("serialization", error.to_string()))?;

    let mut txid = *tx.txid().as_ref();
    txid.reverse();

    Ok(serde_wasm_bindgen::to_value(&BuiltTx {
        tx_hex: hex::encode(tx_bytes),
        txid: hex::encode(txid),
        asset_id: asset_id.to_owned(),
    })?)
}

// ---------------------------------------------------------------------------
// Atomic swap (crates/swap): an offer waits in a one-off slot account; the
// taker builds, proves and signs the whole swap; the maker countersigns the
// one spend that is its own. Every message is JSON the page passes along;
// keys never leave this module.

/// The taker's swap between its message and the maker's answer. One at a
/// time per page: a new take replaces it.
static PENDING_SWAP: std::sync::Mutex<Option<cachet_swap::PendingSwap>> =
    std::sync::Mutex::new(None);

fn swap_error(error: cachet_swap::SwapError) -> JsError {
    JsError::new(&error.to_string())
}

/// Whether a swap slot's unspent notes (`held`) are the `offered` one and
/// nothing else. Plain `&str` errors, testable off wasm.
fn slot_holds_only(
    held: &[cachet_swap::NoteWire],
    offered: &cachet_swap::NoteWire,
) -> Result<(), &'static str> {
    match held {
        [note] if note == offered => Ok(()),
        [] => Err("this swap slot no longer holds the offered note: it was spent or withdrawn"),
        [_] => Err("this swap slot holds another note than the one offered"),
        _ => Err("this swap slot holds more than the offered note: withdraw it and fund it again"),
    }
}

fn slot_checked(slot: u32) -> Result<u32, JsError> {
    if slot < SWAP_SLOTS {
        Ok(slot)
    } else {
        Err(JsError::new("no such swap slot"))
    }
}

/// The address of swap slot `slot` (unified encoding): where a maker sends
/// the exact units it is about to offer.
#[wasm_bindgen]
pub fn swap_slot_address(seed_phrase: &str, slot: u32) -> Result<String, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    encode_unified(
        FullViewingKey::from(&keys.swap_key(slot_checked(slot)?)).address_at(0u32, Scope::External),
    )
}

/// The maker's offer, as JSON: the one note waiting in `slot`, for
/// `want_amount` of `want_asset`. Paid to a fresh address of the main
/// account, so the taker cannot link it to the address this seed hands out.
#[wasm_bindgen]
pub fn swap_make_offer(
    seed_phrase: &str,
    slot: u32,
    want_asset: &str,
    want_amount: u64,
) -> Result<String, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let slot = slot_checked(slot)?;
    let want_bytes: [u8; 32] = hex::decode(want_asset)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| JsError::new("asset id must be 32 bytes of hex"))?;
    let want = Option::<AssetBase>::from(AssetBase::from_bytes(&want_bytes))
        .ok_or_else(|| JsError::new("invalid asset id"))?;

    let guard = wallet_guard();
    let entry = guard
        .as_ref()
        .filter(|entry| entry.owner == keys.default_address().to_raw_address_bytes())
        .ok_or_else(|| JsError::new("wallet not scanned: scan the chain first"))?;
    let notes = entry
        .wallet
        .unspent_notes(SWAP_ACCOUNT_BASE + slot)
        .map_err(|error| JsError::new(&format!("{error}")))?;
    let [(note, path)] = &notes[..] else {
        return Err(JsError::new(if notes.is_empty() {
            "this swap slot holds nothing yet: send it the units to offer and scan"
        } else {
            "this swap slot holds more than one note: withdraw it and fund it again"
        }));
    };
    let anchor = entry
        .wallet
        .anchor()
        .map_err(|error| JsError::new(&format!("{error}")))?;

    // A fresh diversified address of the main account: the wallet finds a
    // payment at any of them, and this one appears nowhere else.
    let mut index = [0u8; 4];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut index);
    let receive = FullViewingKey::from(&keys.spending_key())
        .address_at(u32::from_le_bytes(index) | 0x8000_0000, Scope::External);

    let offer = cachet_swap::make_offer(
        note,
        path,
        anchor,
        &FullViewingKey::from(&keys.swap_key(slot)),
        want,
        want_amount,
        receive,
    )
    .map_err(swap_error)?;
    serde_json::to_string(&offer).map_err(|error| JsError::new(&error.to_string()))
}

/// The taker's side: build the swap the offer describes, from this
/// wallet's main account (witnessed at the offer's anchor), prove it and
/// sign its own spends. Returns the message for the maker, as JSON; the
/// half-built swap stays here for `swap_finish`.
///
/// Heavy: one Halo2 proof for the whole bundle.
#[wasm_bindgen]
pub fn swap_take(
    seed_phrase: &str,
    offer_json: &str,
    target_height: u32,
) -> Result<String, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let offer: cachet_swap::Offer =
        serde_json::from_str(offer_json).map_err(|_| JsError::new("that is not a swap offer"))?;
    let want_bytes: [u8; 32] = hex::decode(&offer.want_asset)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| JsError::new("the offer's asset id is malformed"))?;
    let want = Option::<AssetBase>::from(AssetBase::from_bytes(&want_bytes))
        .ok_or_else(|| JsError::new("the offer's asset id is invalid"))?;
    let anchor_bytes: [u8; 32] = hex::decode(&offer.anchor)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| JsError::new("the offer's anchor is malformed"))?;
    let anchor = Option::<Anchor>::from(Anchor::from_bytes(anchor_bytes))
        .ok_or_else(|| JsError::new("the offer's anchor is invalid"))?;

    let inputs = {
        let guard = wallet_guard();
        let entry = guard
            .as_ref()
            .filter(|entry| entry.owner == keys.default_address().to_raw_address_bytes())
            .ok_or_else(|| JsError::new("wallet not scanned: scan the chain first"))?;
        if !entry.wallet.knows_anchor(&anchor) {
            return Err(JsError::new(
                "this wallet has not seen the block the offer was made at: scan the chain, or ask for a fresh offer",
            ));
        }
        entry
            .wallet
            .select_inputs_at(0, want, offer.want_amount, &anchor)
            .map_err(|error| JsError::new(&format!("{error}")))?
            .inputs
    };

    let (take, pending) = cachet_swap::take(
        &offer,
        &inputs,
        keys.default_address(),
        keys.orchard_ovk(),
        target_height.into(),
        rand::rngs::OsRng,
    )
    .map_err(swap_error)?;
    *PENDING_SWAP
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pending);
    serde_json::to_string(&take).map_err(|error| JsError::new(&error.to_string()))
}

/// The maker's side: check the taker's transaction against the offer this
/// seed made from `slot` and countersign it, or refuse. `tip_height` comes
/// from the public chain API: a transaction that never expires, or expires
/// later than one built at that tip would, is refused. Returns the
/// signature message as JSON.
#[wasm_bindgen]
pub fn swap_countersign(
    seed_phrase: &str,
    slot: u32,
    offer_json: &str,
    take_json: &str,
    tip_height: u32,
) -> Result<String, JsError> {
    let keys = Keys::from_phrase(seed_phrase)?;
    let slot = slot_checked(slot)?;
    let offer: cachet_swap::Offer =
        serde_json::from_str(offer_json).map_err(|_| JsError::new("that is not a swap offer"))?;
    let take: cachet_swap::Take =
        serde_json::from_str(take_json).map_err(|_| JsError::new("that is not a swap answer"))?;
    // The slot holds the offered note and nothing else, as `swap_make_offer`
    // required when the offer was made: a signature for this slot's key is
    // only ever a signature for that one note. The swap crate refuses a
    // take spending a second note under the same signature; this refuses
    // to sign at all for a slot that has more to lose, or no longer holds
    // what it offered.
    {
        let guard = wallet_guard();
        let entry = guard
            .as_ref()
            .filter(|entry| entry.owner == keys.default_address().to_raw_address_bytes())
            .ok_or_else(|| JsError::new("wallet not scanned: scan the chain first"))?;
        let held: Vec<cachet_swap::NoteWire> = entry
            .wallet
            .unspent_notes(SWAP_ACCOUNT_BASE + slot)
            .map_err(|error| JsError::new(&format!("{error}")))?
            .iter()
            .map(|(note, _)| cachet_swap::note_to_wire(note))
            .collect();
        slot_holds_only(&held, &offer.note).map_err(JsError::new)?;
    }
    let signature = cachet_swap::countersign(
        &offer,
        &keys.swap_key(slot),
        &FullViewingKey::from(&keys.spending_key()).to_ivk(Scope::External),
        &take,
        tip_height.into(),
        rand::rngs::OsRng,
    )
    .map_err(swap_error)?;
    serde_json::to_string(&signature).map_err(|error| JsError::new(&error.to_string()))
}

/// The id the swap will have once the taker relays it, read from the take
/// the maker countersigns: a vZSA txid commits to the effecting data, never
/// to proofs or signatures. The maker's page shows the transaction it
/// signed for without asking anyone. Hex, display order.
#[wasm_bindgen]
pub fn swap_take_txid(take_json: &str) -> Result<String, JsError> {
    let take: cachet_swap::Take =
        serde_json::from_str(take_json).map_err(|_| JsError::new("that is not a swap answer"))?;
    cachet_swap::take_txid(&take).map_err(swap_error)
}

#[derive(Serialize)]
struct FinishedSwap {
    tx_hex: String,
    txid: String,
}

/// The taker's last step: add the maker's signature to the pending swap
/// and return the finished transaction, ready to relay.
#[wasm_bindgen]
pub fn swap_finish(countersignature_json: &str) -> Result<JsValue, JsError> {
    let countersignature: cachet_swap::Countersignature =
        serde_json::from_str(countersignature_json)
            .map_err(|_| JsError::new("that is not a swap signature"))?;
    let pending = PENDING_SWAP
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
        .ok_or_else(|| JsError::new("no swap is waiting for a signature on this page"))?;
    let tx = cachet_swap::finish(pending, &countersignature).map_err(swap_error)?;
    let mut tx_bytes = Vec::new();
    tx.write(&mut tx_bytes)
        .map_err(|error| JsError::new(&format!("serialization failed: {error}")))?;
    let mut txid = *tx.txid().as_ref();
    txid.reverse();
    Ok(serde_wasm_bindgen::to_value(&FinishedSwap {
        tx_hex: hex::encode(tx_bytes),
        txid: hex::encode(txid),
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_units_only_ever_seal_an_existing_asset() {
        // Units are minted as before, sealed or not.
        assert_eq!(seal_only(5, false, true), Ok(false));
        assert_eq!(seal_only(5, true, false), Ok(false));
        // Zero units: a seal of an asset that already exists.
        assert_eq!(seal_only(0, true, false), Ok(true));
        // Zero units that do not seal would be an empty action consensus
        // refuses; zero units on a first issuance would create an asset
        // sealed at zero supply.
        assert!(seal_only(0, false, false).is_err());
        assert!(seal_only(0, true, true).is_err());
    }

    #[test]
    fn outputs_above_the_builders_cap_are_refused_not_panicked_on() {
        use zcash_protocol::value::MAX_MONEY;
        assert_eq!(u64::from(output_value(1).unwrap()), 1);
        assert_eq!(u64::from(output_value(MAX_MONEY).unwrap()), MAX_MONEY);
        assert_eq!(output_value(MAX_MONEY + 1), Err(OUTPUT_LIMIT));
        assert_eq!(output_value(u64::MAX), Err(OUTPUT_LIMIT));
        // The message names the cap it enforces.
        assert_eq!(MAX_MONEY, 2_100_000_000_000_000);
        assert!(OUTPUT_LIMIT.contains("2,100,000,000,000,000"));
    }

    #[test]
    fn a_slot_is_countersigned_for_only_while_it_holds_just_the_offer() {
        let note = |value: u64| cachet_swap::NoteWire {
            recipient: "aa".into(),
            value,
            asset: "bb".into(),
            rho: "cc".into(),
            rseed: "dd".into(),
        };
        let offered = note(5);
        assert_eq!(slot_holds_only(&[note(5)], &offered), Ok(()));
        assert!(
            slot_holds_only(&[], &offered).is_err(),
            "spent or withdrawn"
        );
        assert!(
            slot_holds_only(&[note(6)], &offered).is_err(),
            "another note"
        );
        assert!(
            slot_holds_only(&[note(5), note(7)], &offered).is_err(),
            "more than the offer at stake"
        );
    }

    #[test]
    fn seed_round_trip_and_identity_derivation() {
        let phrase = generate_seed_phrase();
        assert_eq!(phrase.split_whitespace().count(), 24);
        let keys = Keys::from_phrase(&phrase).unwrap();
        let asset_a = keys.asset_for("Ticket A").unwrap();
        let asset_b = keys.asset_for("Ticket B").unwrap();
        assert_ne!(asset_a.to_bytes(), asset_b.to_bytes());
        // Same phrase, same description → same asset id (derived identity).
        let again = Keys::from_phrase(&phrase).unwrap();
        assert_eq!(
            again.asset_for("Ticket A").unwrap().to_bytes(),
            asset_a.to_bytes()
        );
    }
}

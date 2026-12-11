//! The whole protocol, natively and without a chain: two wallets, two
//! assets, both notes in one commitment tree, the three messages, then the
//! transaction checked the way a node checks it: the proof, every spend
//! signature and the binding signature, all against the sighash.

use std::ops::Deref;

use cachet_swap::testing::{address, key, note, setup};
use cachet_swap::{Countersignature, Offer, SwapError, Take, countersign, finish, take, take_txid};
use orchard::bundle::BundleVersion;
use orchard::circuit::{OrchardCircuitVersion, VerifyingKey};
use orchard::keys::{FullViewingKey, Scope};
use orchard::note::AssetBase;
use rand::rngs::OsRng;
use zcash_protocol::consensus::BlockHeight;

/// The chain's tip as the maker sees it in these tests: the takers build
/// for block 100, the one after it.
fn tip() -> BlockHeight {
    BlockHeight::from_u32(99)
}

#[test]
fn a_swap_completes_and_verifies_like_a_node_would_check_it() {
    let s = setup();
    // The offer travels as text.
    let offer: Offer = serde_json::from_str(&serde_json::to_string(&s.offer).unwrap()).unwrap();

    let taker_fvk = FullViewingKey::from(&s.taker_key);
    let (take_message, pending) = take(
        &offer,
        &s.taker_inputs,
        address(&s.taker_key),
        taker_fvk.to_ovk(Scope::External),
        BlockHeight::from_u32(100),
        OsRng,
    )
    .unwrap();

    let maker_ivk = FullViewingKey::from(&s.maker_main_key).to_ivk(Scope::External);
    let signature = countersign(
        &offer,
        &s.maker_swap_key,
        &maker_ivk,
        &take_message,
        tip(),
        OsRng,
    )
    .unwrap();
    let tx = finish(pending, &signature).unwrap();

    // The id was known from the take, before the maker signed.
    let mut txid = *tx.txid().as_ref();
    txid.reverse();
    assert_eq!(take_txid(&take_message).unwrap(), hex::encode(txid));

    // Checked as a node would: one sighash for everything.
    let data = tx.deref();
    // vZSA: the ZSA bundle sits in the Ironwood slot, the Orchard one is empty.
    assert!(data.orchard_bundle().is_none());
    let Some(bundle) = data
        .ironwood_bundle()
        .filter(|bundle| bundle.bundle_version() == BundleVersion::zsa())
    else {
        panic!("a swap is an OrchardZSA bundle");
    };
    // ZIP 244: with no transparent input, the shielded signature digest IS
    // the txid digest. Checking against the txid checks the signatures
    // independently of the code that produced them.
    let sighash: [u8; 32] = *tx.txid().as_ref();
    bundle
        .verify_proof(&VerifyingKey::build(OrchardCircuitVersion::ZSA))
        .expect("the proof verifies");
    for action in bundle.actions() {
        action
            .rk()
            .verify(&sighash, action.authorization().sig())
            .expect("every spend is signed for this transaction");
    }
    bundle
        .binding_validating_key()
        .verify(&sighash, bundle.authorization().binding_signature().sig())
        .expect("the binding signature balances every asset");
    assert!(bundle.burn().is_empty());
    assert_eq!(data.issue_bundle().map(|_| ()), None);

    // Each side decrypts what it was promised.
    let maker_gets: Vec<(AssetBase, u64)> = bundle
        .decrypt_outputs_with_keys(&[maker_ivk])
        .into_iter()
        .map(|(_, _, note, _, _)| (note.asset(), note.value().inner()))
        .collect();
    assert_eq!(maker_gets, vec![(s.silver, 30)]);
    let mut taker_gets: Vec<(AssetBase, u64)> = bundle
        .decrypt_outputs_with_keys(&[taker_fvk.to_ivk(Scope::External)])
        .into_iter()
        .map(|(_, _, note, _, _)| (note.asset(), note.value().inner()))
        .collect();
    taker_gets.sort_by_key(|(_, value)| *value);
    assert_eq!(taker_gets, vec![(s.gold, 5), (s.silver, 10)]);

    // And the serialized transaction reads back as itself.
    let mut bytes = Vec::new();
    tx.write(&mut bytes).unwrap();
    let again = zcash_primitives::transaction::Transaction::read(
        bytes.as_slice(),
        zcash_protocol::consensus::BranchId::NuZsa,
    )
    .unwrap();
    assert_eq!(again.txid(), tx.txid());
}

#[test]
fn the_maker_refuses_a_take_that_underpays() {
    let s = setup();
    // The taker builds against a doctored copy asking for less.
    let mut cheaper = s.offer.clone();
    cheaper.want_amount = 20;
    let taker_fvk = FullViewingKey::from(&s.taker_key);
    let (take_message, _) = take(
        &cheaper,
        &s.taker_inputs,
        address(&s.taker_key),
        taker_fvk.to_ovk(Scope::External),
        BlockHeight::from_u32(100),
        OsRng,
    )
    .unwrap();
    let maker_ivk = FullViewingKey::from(&s.maker_main_key).to_ivk(Scope::External);
    assert_eq!(
        countersign(
            &s.offer,
            &s.maker_swap_key,
            &maker_ivk,
            &take_message,
            tip(),
            OsRng
        ),
        Err(SwapError::Refused("it does not pay what the offer asks"))
    );
}

/// `take` with its transaction's expiry height rewritten, as a taker who
/// built it that way would send it. The taker's own signatures no longer
/// cover it, which the maker never looks at: its checks are what is tested.
fn with_expiry(take: &Take, expiry_height: u32) -> Take {
    let mut tx = hex::decode(&take.tx).unwrap();
    // The v6 header: version, version group, branch id, lock time, expiry.
    tx[16..20].copy_from_slice(&expiry_height.to_le_bytes());
    let read = zcash_primitives::transaction::Transaction::read(
        tx.as_slice(),
        zcash_protocol::consensus::BranchId::NuZsa,
    )
    .unwrap();
    assert_eq!(u32::from(read.expiry_height()), expiry_height);
    Take {
        tx: hex::encode(tx),
        ..take.clone()
    }
}

/// A countersigned swap is the taker's to relay until it expires. The maker
/// signs one that expires when a swap built at the tip it sees would, give
/// or take a few blocks, and none that never expires or expires later.
#[test]
fn the_maker_refuses_a_take_that_outlives_a_swap_built_now() {
    let s = setup();
    let taker_fvk = FullViewingKey::from(&s.taker_key);
    // Built for block 100: it expires at 140.
    let (take_message, _) = take(
        &s.offer,
        &s.taker_inputs,
        address(&s.taker_key),
        taker_fvk.to_ovk(Scope::External),
        BlockHeight::from_u32(100),
        OsRng,
    )
    .unwrap();
    let maker_ivk = FullViewingKey::from(&s.maker_main_key).to_ivk(Scope::External);
    let sign = |take: &Take, tip: u32| {
        countersign(
            &s.offer,
            &s.maker_swap_key,
            &maker_ivk,
            take,
            BlockHeight::from_u32(tip),
            OsRng,
        )
    };
    let too_late = Err(SwapError::Refused(
        "it expires later than a swap built now would",
    ));

    // The maker sees the taker's tip, or the chain a few blocks on.
    assert!(sign(&take_message, 99).is_ok());
    assert!(sign(&take_message, 139).is_ok(), "it only ends sooner");
    // Its view may trail the taker's by the margin, and no further:
    // 96 + 40 + 4 is 140, 95 + 40 + 4 is 139.
    assert!(sign(&take_message, 96).is_ok());
    assert_eq!(sign(&take_message, 95), too_late);

    // Height zero is "never expires": the taker could relay it any day.
    assert_eq!(
        sign(&with_expiry(&take_message, 0), 99),
        Err(SwapError::Refused("it never expires"))
    );
    // Far ahead is the same option, with an end nobody will wait for.
    assert_eq!(sign(&with_expiry(&take_message, 1_000_000), 99), too_late);
    assert_eq!(sign(&with_expiry(&take_message, 144), 99), too_late);
    // One block inside the bound is signed: the rewrite itself is not what
    // gets a take refused.
    assert!(sign(&with_expiry(&take_message, 143), 99).is_ok());
}

/// `take` with the `rk` of its action `from` written over the one of its
/// action `to`. A taker spending a second note of the maker's one-off
/// account under the maker's randomizer would send exactly this shape: two
/// actions under one key, so one signature for both.
fn with_rk_copied(take: &Take, from: usize, to: usize) -> Take {
    let mut tx = hex::decode(&take.tx).unwrap();
    let read = zcash_primitives::transaction::Transaction::read(
        tx.as_slice(),
        zcash_protocol::consensus::BranchId::NuZsa,
    )
    .unwrap();
    let Some(bundle) = read.deref().ironwood_bundle() else {
        panic!("a swap is an OrchardZSA bundle");
    };
    let source = <[u8; 32]>::from(bundle.actions()[from].rk());
    let target = <[u8; 32]>::from(bundle.actions()[to].rk());
    let at = tx
        .windows(32)
        .position(|window| window == target)
        .expect("the action's key is in the transaction");
    tx[at..at + 32].copy_from_slice(&source);
    Take {
        tx: hex::encode(tx),
        ..take.clone()
    }
}

/// The maker signs for one key: a take with another action under that key
/// is refused, by the maker and by a registry, before anything is signed or
/// verified.
#[test]
fn one_countersignature_never_authorizes_a_second_spend() {
    let s = setup();
    let taker_fvk = FullViewingKey::from(&s.taker_key);
    let (take_message, _) = take(
        &s.offer,
        &s.taker_inputs,
        address(&s.taker_key),
        taker_fvk.to_ovk(Scope::External),
        BlockHeight::from_u32(100),
        OsRng,
    )
    .unwrap();
    let maker_action = take_message.maker_action as usize;
    let other = usize::from(maker_action == 0);
    let doubled = with_rk_copied(&take_message, maker_action, other);
    let maker_ivk = FullViewingKey::from(&s.maker_main_key).to_ivk(Scope::External);
    let sign =
        |take: &Take| countersign(&s.offer, &s.maker_swap_key, &maker_ivk, take, tip(), OsRng);
    let reason = "another action carries the key the maker signs for";
    assert_eq!(sign(&doubled), Err(SwapError::Refused(reason)));
    assert_eq!(
        cachet_swap::check_take(&s.offer, &doubled),
        Err(SwapError::Refused(reason))
    );
    // The take as built, one action under that key, is signed.
    assert!(sign(&take_message).is_ok());
}

#[test]
fn only_the_maker_can_complete_it() {
    let s = setup();
    let taker_fvk = FullViewingKey::from(&s.taker_key);
    let (take_message, pending) = take(
        &s.offer,
        &s.taker_inputs,
        address(&s.taker_key),
        taker_fvk.to_ovk(Scope::External),
        BlockHeight::from_u32(100),
        OsRng,
    )
    .unwrap();
    let maker_ivk = FullViewingKey::from(&s.maker_main_key).to_ivk(Scope::External);

    // Another key cannot countersign the offer...
    assert_eq!(
        countersign(&s.offer, &key(), &maker_ivk, &take_message, tip(), OsRng),
        Err(SwapError::Refused("this key did not make the offer"))
    );
    // ...and a signature from a key that is not the maker's is refused.
    let forged = Countersignature {
        version: 1,
        signature: hex::encode([7u8; 64]),
    };
    assert!(finish(pending, &forged).is_err());
}

#[test]
fn an_offer_that_does_not_hold_together_is_refused() {
    let s = setup();
    let mut wrong = s.offer.clone();
    wrong.give_amount = 6;
    let taker_fvk = FullViewingKey::from(&s.taker_key);
    let attempt = take(
        &wrong,
        &s.taker_inputs,
        address(&s.taker_key),
        taker_fvk.to_ovk(Scope::External),
        BlockHeight::from_u32(100),
        OsRng,
    );
    assert!(matches!(attempt, Err(SwapError::BadOffer(_))));
    // Not enough of the wanted asset.
    let poor = vec![(
        s.taker_key,
        note(address(&s.taker_key), 3, s.silver),
        s.taker_inputs[0].2.clone(),
    )];
    assert!(matches!(
        take(
            &s.offer,
            &poor,
            address(&s.taker_key),
            taker_fvk.to_ovk(Scope::External),
            BlockHeight::from_u32(100),
            OsRng,
        ),
        Err(SwapError::InsufficientFunds { .. })
    ));
}

/// What a registry runs before holding an offer: a real take passes; a take
/// for another offer, or with the maker's randomizer altered, does not.
#[test]
fn a_registry_can_tell_a_real_take_from_a_fake_one() {
    let s = setup();
    let taker_fvk = FullViewingKey::from(&s.taker_key);
    let (take_message, _) = take(
        &s.offer,
        &s.taker_inputs,
        address(&s.taker_key),
        taker_fvk.to_ovk(Scope::External),
        BlockHeight::from_u32(100),
        OsRng,
    )
    .unwrap();
    assert_eq!(cachet_swap::check_take(&s.offer, &take_message), Ok(()));

    // Aimed at another offer: it spends a note that offer is not about.
    let other = setup();
    assert!(cachet_swap::check_take(&other.offer, &take_message).is_err());

    // The randomizer the maker would sign with no longer fits the action.
    let mut altered = take_message.clone();
    altered.alpha = hex::encode([1u8; 32]);
    assert!(cachet_swap::check_take(&s.offer, &altered).is_err());

    // Not a transaction at all.
    let mut junk = take_message;
    junk.tx = "00".to_owned();
    assert!(cachet_swap::check_take(&s.offer, &junk).is_err());
}

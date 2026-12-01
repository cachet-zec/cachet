//! The database's answer to a listing question must be the reference
//! answer (`AssetListQuery::apply` over the whole listing), whatever the
//! caller typed.
//!
//! Needs a Postgres it may create and drop a scratch database in:
//!
//! ```text
//! CACHET_TEST_DATABASE_URL=postgres://user:pass@localhost:5432/postgres \
//!   cargo test -p cachet-index --test listing -- --ignored
//! ```

use cachet_domain::{AssetListQuery, ChainDescription, ListingOrder, SupplyState};
use cachet_index::{AssetDelta, AssetIndex, Checkpoint, EventRow, ModerationKind};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, Row};

const ISSUERS: [u8; 3] = [0x02, 0x0a, 0xf1];

/// Text an attacker, or an ordinary person, might seal or type.
const HOSTILE: [&str; 9] = [
    "%",
    "_",
    "'",
    "\\",
    "'; DROP TABLE assets; --",
    "\" OR \"\"=\"",
    "$1",
    "harbor' OR '1'='1",
    "\u{e9}dition",
];

fn descriptions() -> Vec<Option<String>> {
    let sealed = |name: &str| Some(ChainDescription::compose(name, &"ab".repeat(32)).unwrap());
    let mut all = vec![
        None,
        Some("Harbor Pass".to_owned()),
        Some("harbor dues 100%".to_owned()),
        Some("under_score".to_owned()),
        Some("\u{c9}dition Sp\u{e9}ciale".to_owned()),
        Some(r#"{"name":"Foreign Harbor","standard":"SAMPLE-1"}"#.to_owned()),
        sealed("Zcon Ticket"),
        sealed("Harbor Master"),
        None,
    ];
    all.extend(
        HOSTILE
            .iter()
            .map(|text| Some(format!("Robert {text} Tables"))),
    );
    all
}

struct Scratch {
    admin_url: String,
    name: String,
    url: String,
}

impl Scratch {
    async fn create() -> Option<Self> {
        let admin_url = std::env::var("CACHET_TEST_DATABASE_URL").ok()?;
        // A database name cannot be a bound parameter. This one is built
        // here from digits only; nothing a caller supplies reaches it.
        let name = format!(
            "cachet_listing_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("admin connect");
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&mut admin)
            .await
            .expect("create scratch database");
        let (base, _) = admin_url.rsplit_once('/').expect("url names a database");
        Some(Self {
            url: format!("{base}/{name}"),
            admin_url,
            name,
        })
    }

    async fn drop(self) {
        let mut admin = PgConnection::connect(&self.admin_url)
            .await
            .expect("admin connect");
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&mut admin)
            .await
            .expect("drop scratch database");
    }
}

async fn fill(index: &AssetIndex) {
    let deltas: Vec<AssetDelta> = descriptions()
        .iter()
        .enumerate()
        .map(|(position, _)| {
            let mut asset_id = [0u8; 32];
            asset_id[0] = position as u8;
            asset_id[1] = 0x5a;
            AssetDelta {
                asset_id,
                issued: 10 + position as u64,
                burned: 0,
                finalized: position % 3 == 0,
                asset_desc_hash: None,
                // Every fifth asset is a burn-only sighting: no issuer.
                issuer_ik: (position % 5 != 4).then(|| [ISSUERS[position % 3]; 33]),
            }
        })
        .collect();
    // One asset per block range, so `ord` follows the position.
    for (height, delta) in deltas.iter().enumerate() {
        index
            .apply(
                std::slice::from_ref(delta),
                &[],
                Checkpoint {
                    tip_height: height as u64 + 1,
                    tip_hash: format!("{height:064x}"),
                },
            )
            .await
            .expect("apply");
    }
    // Later activity on a few assets, out of chain order and with a tie,
    // so "most active first" differs from "newest first". The others keep
    // no height at all and list last.
    let events: Vec<EventRow> = [(2usize, 100u64), (7, 100), (11, 90), (4, 95), (2, 40)]
        .iter()
        .map(|&(position, height)| EventRow {
            asset_id: deltas[position].asset_id,
            height,
            txid: [position as u8; 32],
            kind: cachet_domain::AssetEventKind::Burn,
            amount: 1,
        })
        .collect();
    index
        .apply(
            &[],
            &events,
            Checkpoint {
                tip_height: 200,
                tip_hash: format!("{:064x}", 200),
            },
        )
        .await
        .expect("apply events");
    for (delta, description) in deltas.iter().zip(descriptions()) {
        if let Some(description) = description {
            index
                .record_description(
                    cachet_domain::AssetId::from_bytes(delta.asset_id),
                    &description,
                )
                .await
                .expect("record description");
        }
    }
    // The operator withholds one description: that asset lists as unnamed.
    index
        .hide(
            ModerationKind::Description,
            &deltas[1].asset_id,
            Some("test"),
        )
        .await
        .expect("hide");
}

fn questions() -> Vec<AssetListQuery> {
    let mut searches: Vec<Option<String>> = vec![None];
    for typed in [
        "harbor",
        "HARBOR ",
        "zcon",
        "foreign",
        "sample-1",
        "00",
        "0a0a",
        "5a",
        "zz",
        // identifier prefixes: odd length, an issuer key, a whole id, too long
        "0",
        "05",
        "055",
        "f1f1f",
        "0a0a0a0a0",
        "ha",
        "h",
    ]
    .iter()
    .chain(HOSTILE.iter())
    {
        searches.push(AssetListQuery::search_text(typed));
    }
    let mut all = Vec::new();
    for search in &searches {
        for resolved_only in [false, true] {
            for issuer in [None, Some(vec![ISSUERS[1]; 33]), Some(vec![0x77; 33])] {
                for supply in [None, Some(SupplyState::Sealed), Some(SupplyState::Open)] {
                    for order in [
                        ListingOrder::Newest,
                        ListingOrder::NamedFirst,
                        ListingOrder::Active,
                    ] {
                        for (offset, limit) in [
                            (0, None),
                            (0, Some(5)),
                            (3, Some(4)),
                            (100, Some(5)),
                            (0, Some(0)),
                        ] {
                            for hidden_issuers in [vec![], vec![vec![ISSUERS[2]; 33]]] {
                                all.push(AssetListQuery {
                                    hidden_issuers,
                                    resolved_only,
                                    issuer: issuer.clone(),
                                    supply,
                                    search: search.clone(),
                                    order,
                                    offset,
                                    limit,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    all
}

async fn assert_database_agrees_with_the_reference(index: &AssetIndex) {
    let whole = index.list().await.expect("list");
    assert_eq!(whole.len(), descriptions().len());
    for question in questions() {
        let answered = index.list_page(&question).await.expect("list_page");
        assert_eq!(answered, question.apply(whole.clone()), "{question:?}");
    }
}

#[tokio::test]
#[ignore = "requires Postgres (CACHET_TEST_DATABASE_URL)"]
async fn the_database_answers_what_the_reference_answers() {
    let Some(scratch) = Scratch::create().await else {
        panic!("set CACHET_TEST_DATABASE_URL to run this test");
    };
    let index = AssetIndex::connect(&scratch.url).await.expect("connect");
    fill(&index).await;

    assert_database_agrees_with_the_reference(&index).await;
    // Whatever was typed or sealed, it was data: the tables are intact.
    assert_eq!(
        index.list().await.expect("list").len(),
        descriptions().len()
    );

    // Whether a bundle holds an image is noted when it is stored, and a
    // listing asks for it without reading a bundle.
    {
        use cachet_index::MetadataStore;
        let with_image = index
            .put(br#"{"name":"A","image_data_uri":"data:image/png;base64,AAAA"}"#.to_vec())
            .await
            .expect("put")
            .sha256;
        let without = index
            .put(br#"{"name":"B","image_data_uri":null}"#.to_vec())
            .await
            .expect("put")
            .sha256;
        let visible = index
            .visible_image_hashes(&[with_image, without, [0x42; 32]])
            .await
            .expect("visible");
        assert!(visible.contains(&with_image));
        assert_eq!(visible.len(), 1);
        // Stored again, the same bytes add nothing (the orphan gauge
        // counts only what a put really added).
        let again = index
            .put(br#"{"name":"B","image_data_uri":null}"#.to_vec())
            .await
            .expect("put");
        assert_eq!(again.sha256, without);
        assert!(!again.added);
    }

    // The swap board: one take holds an offer; the hold lapses; an answer
    // must name the take it answers; closing needs the right token.
    {
        use cachet_index::{MetadataStore, SWAP_MAKER_AWAY_SECS, SWAP_TAKE_HOLD_SECS, SwapRow};
        let row = SwapRow {
            id: "offer-1".to_owned(),
            offer: "{}".to_owned(),
            give_asset: [1; 32],
            give_amount: 5,
            want_asset: [2; 32],
            want_amount: 30,
            maker_token: [9; 32],
            created_at: 1_000,
            expires_at: 100_000,
            maker_seen_at: 1_000,
            take: None,
            taker_token: None,
            taken_at: None,
            countersignature: None,
            txid: None,
            closed: false,
        };
        index.swap_insert(row).await.expect("insert");
        assert_eq!(
            index.swap_list_open(1_000, 10).await.expect("list").len(),
            1
        );
        // Its maker gone quiet, it is off the board and cannot be taken,
        // until the maker's page (and only it) checks in again.
        let quiet = 1_000 + SWAP_MAKER_AWAY_SECS;
        assert!(
            index
                .swap_list_open(quiet, 10)
                .await
                .expect("list")
                .is_empty()
        );
        assert!(
            !index
                .swap_take("offer-1", "take-a", [7; 32], 2_000)
                .await
                .expect("take")
        );
        assert!(
            !index
                .swap_seen("offer-1", [7; 32], 2_000)
                .await
                .expect("seen")
        );
        assert!(
            index
                .swap_seen("offer-1", [9; 32], 2_000)
                .await
                .expect("seen")
        );
        assert!(
            index
                .swap_take("offer-1", "take-a", [7; 32], 2_000)
                .await
                .expect("take")
        );
        assert!(
            !index
                .swap_take("offer-1", "take-b", [8; 32], 2_001)
                .await
                .expect("take")
        );
        assert!(
            index
                .swap_list_open(2_001, 10)
                .await
                .expect("list")
                .is_empty()
        );
        // Unanswered past the hold, it reopens and a new take replaces the old.
        let later = 2_000 + SWAP_TAKE_HOLD_SECS;
        assert!(
            index
                .swap_seen("offer-1", [9; 32], later)
                .await
                .expect("seen")
        );
        assert_eq!(
            index.swap_list_open(later, 10).await.expect("list").len(),
            1
        );
        assert!(
            index
                .swap_take("offer-1", "take-b", [8; 32], later)
                .await
                .expect("take")
        );
        assert!(
            !index
                .swap_countersign("offer-1", [9; 32], 2_000, "sig-a", "tx-a")
                .await
                .expect("sign")
        );
        assert!(
            !index
                .swap_countersign("offer-1", [8; 32], later, "sig-b", "tx-b")
                .await
                .expect("sign")
        );
        assert!(
            index
                .swap_countersign("offer-1", [9; 32], later, "sig-b", "tx-b")
                .await
                .expect("sign")
        );
        // Once countersigned, the take is no longer the maker's to release.
        assert!(
            !index
                .swap_release("offer-1", [9; 32])
                .await
                .expect("release")
        );
        let row = index.swap_get("offer-1").await.expect("get").expect("row");
        assert_eq!(row.take.as_deref(), Some("take-b"));
        assert_eq!(row.countersignature.as_deref(), Some("sig-b"));
        // The countersignature names the transaction to look for.
        assert_eq!(row.txid.as_deref(), Some("tx-b"));
        let awaiting = index.swap_awaiting_fill().await.expect("awaiting");
        assert_eq!(awaiting.len(), 1);
        assert_eq!(
            index
                .swap_for_txid("tx-b")
                .await
                .expect("by txid")
                .map(|row| row.id),
            Some("offer-1".to_owned())
        );
        assert!(!index.swap_close("offer-1", [7; 32]).await.expect("close"));
        assert!(index.swap_close("offer-1", [8; 32]).await.expect("close"));
        assert_eq!(index.swap_sweep(100_000 + 86_401).await.expect("sweep"), 1);

        // A fill outlives its swept offer, and recording it twice is one.
        let fill = cachet_index::SwapFill {
            txid: "tx-b".to_owned(),
            offer_id: "offer-1".to_owned(),
            give_asset: [1; 32],
            give_amount: 5,
            want_asset: [2; 32],
            want_amount: 30,
            height: 42,
        };
        index.swap_record_fill(&fill).await.expect("fill");
        index.swap_record_fill(&fill).await.expect("fill again");
        assert_eq!(index.swap_fill("tx-b").await.expect("fill"), Some(fill));
        assert!(index.swap_fill("tx-a").await.expect("fill").is_none());
        assert!(
            index
                .swap_awaiting_fill()
                .await
                .expect("awaiting")
                .is_empty()
        );
    }

    // The journal outlives the chain: a description whose asset is no
    // longer indexed is "kept", one still on chain is not, a withheld one
    // is left out.
    let gone = cachet_domain::AssetId::from_bytes([0xee; 32]);
    let gone_withheld = cachet_domain::AssetId::from_bytes([0xef; 32]);
    let sealed = ChainDescription::compose("Gone With The Reset", &"cd".repeat(32)).unwrap();
    for id in [gone, gone_withheld] {
        index
            .record_description(id, &sealed)
            .await
            .expect("journal");
    }
    index
        .hide(
            ModerationKind::Description,
            gone_withheld.as_bytes(),
            Some("test"),
        )
        .await
        .expect("hide");
    let (kept, total) = index.kept_off_chain(10, 0).await.expect("kept");
    assert_eq!((kept.len(), total), (1, 1));
    assert_eq!(kept[0], (gone, sealed.clone()));
    assert_eq!(index.kept_off_chain(10, 1).await.expect("kept").0.len(), 0);
    assert_eq!(
        index.kept_description(gone).await.expect("kept one"),
        Some(sealed)
    );
    assert_eq!(
        index
            .kept_description(gone_withheld)
            .await
            .expect("kept one"),
        None
    );
    // An issuer the operator withholds stays withheld once its assets are
    // gone: the journal learned the key while the chain still said it.
    let listed = index.list().await.expect("list");
    let lost = listed
        .iter()
        .find(|asset| asset.description.is_some() && asset.issuer.is_some())
        .expect("a described asset with an issuer")
        .clone();
    let lost_issuer = hex::decode(lost.issuer.as_deref().unwrap()).unwrap();
    let pool = PgPoolOptions::new()
        .connect(&scratch.url)
        .await
        .expect("pool");
    let remembered: Option<Vec<u8>> =
        sqlx::query("SELECT issuer_ik FROM asset_descriptions WHERE asset_id = $1")
            .bind(lost.asset_id.as_bytes().as_slice())
            .fetch_one(&pool)
            .await
            .expect("journal row")
            .get("issuer_ik");
    assert_eq!(remembered.as_deref(), Some(lost_issuer.as_slice()));
    sqlx::query("DELETE FROM assets WHERE asset_id = $1")
        .bind(lost.asset_id.as_bytes().as_slice())
        .execute(&pool)
        .await
        .expect("stand in for a reset");
    assert!(
        index
            .kept_description(lost.asset_id)
            .await
            .expect("kept one")
            .is_some()
    );
    index
        .hide(ModerationKind::Issuer, &lost_issuer, Some("test"))
        .await
        .expect("hide issuer");
    assert_eq!(
        index
            .kept_description(lost.asset_id)
            .await
            .expect("kept one"),
        None
    );
    assert!(
        index
            .kept_off_chain(100, 0)
            .await
            .expect("kept")
            .0
            .iter()
            .all(|(id, _)| *id != lost.asset_id)
    );
    index
        .unhide(ModerationKind::Issuer, &lost_issuer)
        .await
        .expect("unhide issuer");
    pool.close().await;
    // Minted again: back on chain, no longer kept.
    index
        .apply(
            &[AssetDelta {
                asset_id: *lost.asset_id.as_bytes(),
                issued: lost.total_supply,
                burned: 0,
                finalized: lost.finalized,
                asset_desc_hash: None,
                issuer_ik: Some(lost_issuer.clone().try_into().expect("33 bytes")),
            }],
            &[],
            Checkpoint {
                tip_height: 10_000,
                tip_hash: "f".repeat(64),
            },
        )
        .await
        .expect("apply");
    assert_eq!(
        index
            .kept_description(lost.asset_id)
            .await
            .expect("kept one"),
        None
    );

    let on_chain = index.list().await.expect("list")[0].asset_id;
    assert_eq!(
        index.kept_description(on_chain).await.expect("kept one"),
        None
    );

    // Rows written before the derived columns existed are recomputed when
    // the index connects, and answer the same.
    drop(index);
    let pool = PgPoolOptions::new()
        .connect(&scratch.url)
        .await
        .expect("pool");
    sqlx::query("UPDATE asset_descriptions SET search_text = NULL, name_rank = NULL")
        .execute(&pool)
        .await
        .expect("forget derived names");
    let index = AssetIndex::connect(&scratch.url).await.expect("reconnect");
    let missing: i64 = sqlx::query(
        "SELECT COUNT(*) AS missing FROM asset_descriptions
         WHERE search_text IS NULL OR name_rank IS NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("count")
    .get("missing");
    assert_eq!(missing, 0);
    assert_database_agrees_with_the_reference(&index).await;

    pool.close().await;
    drop(index);
    scratch.drop().await;
}

// Amounts. An on-chain amount is a u64 and an asset's totals are sums of
// them, so neither fits a BIGINT. Whatever the chain carries, the fold
// commits, the checkpoint advances, and what is read back is what was
// written.

/// Two of these pass `i64::MAX`, four pass `u64::MAX`.
const LARGE: u64 = 5_000_000_000_000_000_000;

fn tip(height: u64) -> Checkpoint {
    Checkpoint {
        tip_height: height,
        tip_hash: format!("{height:064x}"),
    }
}

fn mint(asset: u8, issuer: u8, issued: u64) -> AssetDelta {
    AssetDelta {
        asset_id: [asset; 32],
        issued,
        burned: 0,
        finalized: false,
        asset_desc_hash: None,
        issuer_ik: Some([issuer; 33]),
    }
}

fn burn(asset: u8, burned: u64) -> AssetDelta {
    AssetDelta {
        asset_id: [asset; 32],
        issued: 0,
        burned,
        finalized: false,
        asset_desc_hash: None,
        issuer_ik: None,
    }
}

fn event(asset: u8, height: u64, kind: cachet_domain::AssetEventKind, amount: u64) -> EventRow {
    EventRow {
        asset_id: [asset; 32],
        height,
        txid: [height as u8; 32],
        kind,
        amount,
    }
}

async fn scratch_index() -> (Scratch, AssetIndex) {
    let Some(scratch) = Scratch::create().await else {
        panic!("set CACHET_TEST_DATABASE_URL to run this test");
    };
    let index = AssetIndex::connect(&scratch.url).await.expect("connect");
    (scratch, index)
}

/// What the database holds for one asset, digit for digit.
async fn stored_totals(url: &str, asset: u8) -> (String, String) {
    let pool = PgPoolOptions::new().connect(url).await.expect("pool");
    let row = sqlx::query(
        "SELECT issued::TEXT AS issued, burned::TEXT AS burned FROM assets WHERE asset_id = $1",
    )
    .bind([asset; 32].as_slice())
    .fetch_one(&pool)
    .await
    .expect("asset row");
    let totals = (row.get("issued"), row.get("burned"));
    pool.close().await;
    totals
}

async fn supply_of(index: &AssetIndex, asset: u8) -> u64 {
    index
        .get_asset(cachet_domain::AssetId::from_bytes([asset; 32]))
        .await
        .expect("get asset")
        .expect("indexed")
        .total_supply
}

#[tokio::test]
#[ignore = "requires Postgres (CACHET_TEST_DATABASE_URL)"]
async fn the_largest_mint_the_chain_carries_is_indexed() {
    use cachet_domain::AssetEventKind::Issuance;
    let (scratch, index) = scratch_index().await;

    index
        .apply(
            &[mint(1, ISSUERS[0], u64::MAX)],
            &[event(1, 7, Issuance, u64::MAX)],
            tip(7),
        )
        .await
        .expect("apply");
    assert_eq!(index.checkpoint().await.expect("checkpoint"), Some(tip(7)));
    assert_eq!(
        stored_totals(&scratch.url, 1).await,
        (u64::MAX.to_string(), "0".to_owned())
    );
    // Every read of it answers, with every unit.
    assert_eq!(supply_of(&index, 1).await, u64::MAX);
    assert_eq!(index.list().await.expect("list")[0].total_supply, u64::MAX);
    let page = index
        .list_page(&AssetListQuery::default())
        .await
        .expect("list_page");
    assert_eq!(page.items[0].total_supply, u64::MAX);
    assert_eq!(
        index.collections().await.expect("collections")[0].total_supply,
        u64::MAX
    );

    // A chain folded again from its start replaces the index, as large.
    index
        .replace(
            &[mint(1, ISSUERS[0], u64::MAX), mint(2, ISSUERS[1], u64::MAX)],
            &[
                event(1, 2, Issuance, u64::MAX),
                event(2, 3, Issuance, u64::MAX),
            ],
            tip(3),
        )
        .await
        .expect("replace");
    assert_eq!(index.checkpoint().await.expect("checkpoint"), Some(tip(3)));
    assert_eq!(supply_of(&index, 1).await, u64::MAX);
    assert_eq!(supply_of(&index, 2).await, u64::MAX);

    drop(index);
    scratch.drop().await;
}

#[tokio::test]
#[ignore = "requires Postgres (CACHET_TEST_DATABASE_URL)"]
async fn mints_of_one_asset_add_up_past_a_bigint() {
    let (scratch, index) = scratch_index().await;

    for height in 1..=2 {
        index
            .apply(&[mint(1, ISSUERS[0], LARGE)], &[], tip(height))
            .await
            .expect("apply");
        assert_eq!(
            index.checkpoint().await.expect("checkpoint"),
            Some(tip(height))
        );
    }
    assert_eq!(
        stored_totals(&scratch.url, 1).await,
        ("10000000000000000000".to_owned(), "0".to_owned())
    );
    assert_eq!(supply_of(&index, 1).await, 10_000_000_000_000_000_000);

    // The issued total is a sum with no ceiling: kept to the digit past
    // u64, where the supply read from it stops at the most a u64 says.
    for height in 3..=4 {
        index
            .apply(&[mint(1, ISSUERS[0], LARGE)], &[], tip(height))
            .await
            .expect("apply");
    }
    assert_eq!(
        stored_totals(&scratch.url, 1).await,
        ("20000000000000000000".to_owned(), "0".to_owned())
    );
    assert_eq!(supply_of(&index, 1).await, u64::MAX);
    // Burns come off the whole total, not off what a u64 kept of it.
    index
        .apply(&[burn(1, LARGE)], &[], tip(5))
        .await
        .expect("apply");
    assert_eq!(index.checkpoint().await.expect("checkpoint"), Some(tip(5)));
    assert_eq!(
        stored_totals(&scratch.url, 1).await,
        (
            "20000000000000000000".to_owned(),
            "5000000000000000000".to_owned()
        )
    );
    assert_eq!(supply_of(&index, 1).await, 15_000_000_000_000_000_000);

    drop(index);
    scratch.drop().await;
}

#[tokio::test]
#[ignore = "requires Postgres (CACHET_TEST_DATABASE_URL)"]
async fn an_event_above_i64_is_recorded_as_it_happened() {
    use cachet_domain::AssetEventKind::{Burn, Issuance};
    let (scratch, index) = scratch_index().await;
    let above = i64::MAX as u64 + 1;

    // The events alone: nothing but their own amounts is in question.
    index
        .apply(
            &[],
            &[event(1, 4, Issuance, u64::MAX), event(1, 9, Burn, above)],
            tip(9),
        )
        .await
        .expect("apply");
    assert_eq!(index.checkpoint().await.expect("checkpoint"), Some(tip(9)));

    let events = index
        .events(cachet_domain::AssetId::from_bytes([1; 32]))
        .await
        .expect("events");
    assert_eq!(
        events
            .iter()
            .map(|event| (event.kind.clone(), event.height, event.amount))
            .collect::<Vec<_>>(),
        [(Issuance, 4, u64::MAX), (Burn, 9, above)]
    );

    drop(index);
    scratch.drop().await;
}

#[tokio::test]
#[ignore = "requires Postgres (CACHET_TEST_DATABASE_URL)"]
async fn a_collection_sums_past_a_bigint() {
    let (scratch, index) = scratch_index().await;

    index
        .apply(
            &[mint(1, ISSUERS[0], LARGE), mint(2, ISSUERS[0], LARGE)],
            &[],
            tip(1),
        )
        .await
        .expect("apply");
    assert_eq!(index.checkpoint().await.expect("checkpoint"), Some(tip(1)));
    let collections = index.collections().await.expect("collections");
    assert_eq!(collections.len(), 1);
    assert_eq!(collections[0].asset_count, 2);
    assert_eq!(collections[0].total_supply, 10_000_000_000_000_000_000);

    // Past u64 the sum stops at the most its type says, and still answers.
    let more: Vec<AssetDelta> = (3..=6)
        .map(|asset| mint(asset, ISSUERS[1], LARGE))
        .collect();
    index.apply(&more, &[], tip(2)).await.expect("apply");
    assert_eq!(index.checkpoint().await.expect("checkpoint"), Some(tip(2)));
    let collections = index.collections().await.expect("collections");
    assert_eq!(
        collections
            .iter()
            .map(|collection| (collection.asset_count, collection.total_supply))
            .collect::<Vec<_>>(),
        [(4, u64::MAX), (2, 10_000_000_000_000_000_000)]
    );

    drop(index);
    scratch.drop().await;
}

#[tokio::test]
#[ignore = "requires Postgres (CACHET_TEST_DATABASE_URL)"]
async fn wider_amounts_are_still_never_negative() {
    let (scratch, index) = scratch_index().await;
    index
        .apply(
            &[mint(1, ISSUERS[0], 1)],
            &[event(1, 1, cachet_domain::AssetEventKind::Issuance, 1)],
            tip(1),
        )
        .await
        .expect("apply");

    let pool = PgPoolOptions::new()
        .connect(&scratch.url)
        .await
        .expect("pool");
    let types: Vec<String> = sqlx::query(
        "SELECT data_type FROM information_schema.columns
         WHERE (table_name, column_name) IN
               (('assets', 'issued'), ('assets', 'burned'), ('asset_events', 'amount'))",
    )
    .fetch_all(&pool)
    .await
    .expect("column types")
    .iter()
    .map(|row| row.get("data_type"))
    .collect();
    assert_eq!(types, ["numeric", "numeric", "numeric"]);
    for statement in [
        "UPDATE assets SET issued = -1",
        "UPDATE assets SET burned = -1",
        "UPDATE asset_events SET amount = -1",
    ] {
        assert!(
            sqlx::query(statement).execute(&pool).await.is_err(),
            "{statement}"
        );
    }

    pool.close().await;
    drop(index);
    scratch.drop().await;
}

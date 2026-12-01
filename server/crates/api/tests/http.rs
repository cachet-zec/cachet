//! Black-box tests of the HTTP surface against the in-memory backend.
//! These pin the API contract: status codes, problem+json shape, and the
//! issuance flow. They must keep passing unchanged when the OrchardZSA
//! backend replaces the in-memory one.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use cachet_chain::memory::InMemoryChain;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn app() -> Router {
    // with_health mirrors the binary: the probe is mounted separately so
    // it can live outside the rate-limit layer in production.
    cachet_api::with_health(cachet_api::router(
        Arc::new(InMemoryChain::new()),
        Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        false,
        None,
    ))
}

/// An app with the admin surface enabled under a known token.
const ADMIN_TOKEN: &str = "test-admin-token-with-thirty-two-plus-characters";

fn admin_app() -> Router {
    cachet_api::router_with(cachet_api::RouterOptions {
        chain: Arc::new(InMemoryChain::new()),
        metadata: Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        read_only: true,
        snapshot_key: None,
        admin_token: Some(ADMIN_TOKEN.to_owned()),
        mint_webhook: None,
        trust_proxy: false,
        mints_paused: false,
        relay_breaker: None,
        proof_checks: None,
    })
}

/// Signed bytes the fake node accepts when relayed, for the tests that
/// need a relay to land.
const LANDING_TX_HEX: &str = "c0ffee";

/// An admin app whose breaker trips past `threshold` relays landed in the
/// window, on a node that accepts [`LANDING_TX_HEX`] and nothing else.
/// Behind a declared proxy, so a test says which client a relay comes from.
fn breaker_app(threshold: u32) -> Router {
    let chain = InMemoryChain::new();
    chain.accept_relay_of(&hex::decode(LANDING_TX_HEX).unwrap());
    cachet_api::router_with(cachet_api::RouterOptions {
        chain: Arc::new(chain),
        metadata: Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        read_only: true,
        snapshot_key: None,
        admin_token: Some(ADMIN_TOKEN.to_owned()),
        mint_webhook: None,
        trust_proxy: true,
        mints_paused: false,
        relay_breaker: Some((threshold, 600)),
        proof_checks: None,
    })
}

/// A relay of `tx_hex` sent by the client at `203.0.113.<client>`.
fn relay_from(client: u8, tx_hex: &str) -> Request<Body> {
    Request::post("/api/v1/relay")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", format!("203.0.113.{client}"))
        .body(Body::from(json!({ "tx_hex": tx_hex }).to_string()))
        .unwrap()
}

async fn mints_paused(app: &Router) -> Value {
    let (_, chain) = send(
        app,
        Request::get("/api/v1/chain").body(Body::empty()).unwrap(),
    )
    .await;
    chain["mints_paused"].clone()
}

fn read_only_app() -> Router {
    cachet_api::router(
        Arc::new(InMemoryChain::new()),
        Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        true,
        None,
    )
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn health_is_alive() {
    let (status, _) = send(
        &app(),
        Request::get("/healthz").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn openapi_document_is_served() {
    let (status, body) = send(
        &app(),
        Request::get("/api/openapi.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["info"]["title"], "Cachet API");
    assert!(body["paths"]["/api/v1/assets"].is_object());
}

#[tokio::test]
async fn issue_then_fetch_asset() {
    let app = app();

    let (status, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Cachet Demo Ticket", "amount": 1000}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(issued["txid"].as_str().unwrap().len(), 64);

    // The issuance receipt hands back the asset id; the read path must
    // resolve it.
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();
    assert_eq!(asset_id.len(), 64);
    let (status, asset) = send(
        &app,
        Request::get(format!("/api/v1/assets/{asset_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(asset["total_supply"], 1000);
    assert_eq!(asset["finalized"], false);
}

#[tokio::test]
async fn validation_errors_are_problem_json() {
    let (status, body) = send(
        &app(),
        post_json("/api/v1/assets", json!({"description": "X", "amount": 0})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["status"], 400);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .contains("greater than zero")
    );
}

#[tokio::test]
async fn unknown_asset_is_404() {
    let missing = "0".repeat(64);
    let (status, body) = send(
        &app(),
        Request::get(format!("/api/v1/assets/{missing}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["type"], "https://cachetzec.com/problems/unknown-asset");
}

#[tokio::test]
async fn malformed_asset_id_is_400() {
    let (status, _) = send(
        &app(),
        Request::get("/api/v1/assets/not-hex")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn list_assets_newest_first_with_descriptions() {
    let app = app();
    send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "First", "amount": 10}),
        ),
    )
    .await;
    send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Second", "amount": 20, "finalize": true}),
        ),
    )
    .await;

    let (status, body) = send(
        &app,
        Request::get("/api/v1/assets").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list = body.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["description"], "Second");
    assert_eq!(list[0]["finalized"], true);
    assert_eq!(list[1]["description"], "First");
    assert_eq!(list[1]["total_supply"], 10);
}

#[tokio::test]
async fn resolved_filter_composes_with_limit() {
    // Every asset the in-memory chain mints carries a description, so it
    // cannot produce the unresolved case; what is checked here is that the
    // filter keeps resolved assets and that `limit` applies AFTER it, so
    // asking for one resolved asset returns one rather than whatever is
    // resolved among the newest one.
    let app = app();
    for (description, amount) in [("First", 10), ("Second", 20)] {
        send(
            &app,
            post_json(
                "/api/v1/assets",
                json!({"description": description, "amount": amount}),
            ),
        )
        .await;
    }

    let (status, body) = send(
        &app,
        Request::get("/api/v1/assets?resolved=true")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list = body.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|asset| !asset["name_source"].is_null()));

    let (status, body) = send(
        &app,
        Request::get("/api/v1/assets?resolved=true&limit=1")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 1);

    // Omitting the parameter must not narrow anything: the unfiltered
    // listing stays the default.
    let (_, body) = send(
        &app,
        Request::get("/api/v1/assets").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(body.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn transfer_then_burn_cycle() {
    let app = app();

    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Cycle Asset", "amount": 1000}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();

    let (status, transferred) = send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/transfers"),
            json!({"amount": 300, "recipient": "account:1"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(transferred["txid"].as_str().unwrap().len(), 64);

    let (status, _) = send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/burns"),
            json!({"amount": 200}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    // Burn reduces supply; transfer does not.
    let (_, asset) = send(
        &app,
        Request::get(format!("/api/v1/assets/{asset_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(asset["total_supply"], 800);
}

#[tokio::test]
async fn transfer_more_than_held_is_unprocessable() {
    let app = app();
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Tiny", "amount": 5}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();

    let (status, body) = send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/transfers"),
            json!({"amount": 50, "recipient": "account:1"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/insufficient-funds"
    );
}

#[tokio::test]
async fn malformed_recipient_is_400() {
    let app = app();
    let (_, issued) = send(
        &app,
        post_json("/api/v1/assets", json!({"description": "R", "amount": 5})),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();

    let (status, _) = send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/transfers"),
            json!({"amount": 1, "recipient": "account:not-a-number"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn metadata_upload_binds_name_and_image_to_the_asset() {
    let app = app();

    // A 1x1 transparent PNG.
    let png_data_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    let (status, uploaded) = send(
        &app,
        post_json(
            "/api/v1/metadata",
            json!({
                "name": "Zcon Ticket 2027",
                "description": "Admits one, shielded.",
                "image_data_uri": png_data_uri,
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sha256 = uploaded["sha256"].as_str().unwrap().to_owned();
    let chain_description = uploaded["chain_description"].as_str().unwrap().to_owned();
    assert!(chain_description.contains("Zcon Ticket 2027"));
    assert!(chain_description.len() <= 512);

    // The bundle is retrievable by hash, byte-exact.
    let (status, bundle) = send(
        &app,
        Request::get(format!("/api/v1/metadata/{sha256}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bundle["name"], "Zcon Ticket 2027");

    // Issue with the composed description: the listing shows the display
    // name and points at the same-origin image.
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": chain_description, "amount": 100}),
        ),
    )
    .await;
    assert_eq!(issued["asset_id"].as_str().unwrap().len(), 64);

    let (_, list) = send(
        &app,
        Request::get("/api/v1/assets").body(Body::empty()).unwrap(),
    )
    .await;
    let entry = &list.as_array().unwrap()[0];
    assert_eq!(entry["display_name"], "Zcon Ticket 2027");
    assert_eq!(
        entry["image_path"],
        format!("/api/v1/metadata/{sha256}/image")
    );

    // And the image itself is served.
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/metadata/{sha256}/image"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"].to_str().unwrap(),
        "image/png"
    );
}

#[tokio::test]
async fn unknown_metadata_hash_is_404_and_bad_image_rejected() {
    let app = app();
    let missing = "ee".repeat(32);
    let (status, body) = send(
        &app,
        Request::get(format!("/api/v1/metadata/{missing}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["type"], "https://cachetzec.com/problems/not-found");

    let (status, _) = send(
        &app,
        post_json(
            "/api/v1/metadata",
            json!({"name": "X", "image_data_uri": "data:image/svg+xml;base64,AAAA"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// The largest bundle the domain accepts fits the upload's body cap, even
/// with its text JSON-escaped; a body past the cap is refused with a
/// problem document before it is parsed.
#[tokio::test]
async fn the_upload_body_cap_holds_the_largest_bundle_and_nothing_much_larger() {
    let app = app();
    let prefix = "data:image/png;base64,";
    let png_head = "iVBORw0KGgo";
    let image = format!(
        "{prefix}{png_head}{}",
        "A".repeat(
            cachet_domain::metadata::MAX_IMAGE_DATA_URI_BYTES - prefix.len() - png_head.len()
        )
    );
    // Quotes are escaped on the wire: twice the bytes.
    let description = "\"".repeat(cachet_domain::metadata::MAX_LONG_DESCRIPTION_BYTES);
    let link = format!("https://example.com/{}", "a".repeat(2_048 - 20));
    let largest = json!({
        "name": "N".repeat(cachet_domain::metadata::MAX_NAME_BYTES),
        "description": description,
        "image_data_uri": image,
        "external_url": link,
    });
    assert!(largest.to_string().len() < cachet_api::METADATA_BODY_LIMIT_BYTES);
    let (status, _) = send(&app, post_json("/api/v1/metadata", largest)).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = send(
        &app,
        post_json(
            "/api/v1/metadata",
            json!({"name": "X", "description": "x".repeat(cachet_api::METADATA_BODY_LIMIT_BYTES)}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/payload-too-large"
    );

    // A link past its own cap is a validation error.
    let (status, _) = send(
        &app,
        post_json(
            "/api/v1/metadata",
            json!({"name": "X", "external_url": format!("https://example.com/{}", "a".repeat(2_048))}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// A name the 512-byte envelope cannot carry is refused before anything is
/// stored: no orphan bundle is left behind the 400.
#[tokio::test]
async fn an_upload_whose_envelope_cannot_be_composed_stores_nothing() {
    use sha2::Digest;
    let app = app();
    // 120 bytes of name, six bytes each once JSON-escaped in the envelope.
    let name = "\u{1}".repeat(120);
    let bundle = cachet_domain::MetadataBundle::new(name.clone(), None, None, None).unwrap();
    let sha256 = hex::encode(sha2::Sha256::digest(bundle.to_canonical_bytes()));
    let (status, body) = send(&app, post_json("/api/v1/metadata", json!({ "name": name }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["detail"].as_str().unwrap().contains("512 bytes"));
    let (status, _) = send(
        &app,
        Request::get(format!("/api/v1/metadata/{sha256}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nothing was stored");
}

/// What an upload adds to the store counts toward the orphan pool at once,
/// not only after the collector's next pass.
#[tokio::test]
async fn an_upload_counts_toward_the_orphan_pool_at_once() {
    let app = app();
    let before = cachet_api::ORPHAN_BYTES.load(std::sync::atomic::Ordering::Relaxed);
    let name = format!("Orphan gauge {}", "o".repeat(64));
    let bundle = cachet_domain::MetadataBundle::new(name.clone(), None, None, None).unwrap();
    let (status, _) = send(&app, post_json("/api/v1/metadata", json!({ "name": name }))).await;
    assert_eq!(status, StatusCode::CREATED);
    // Other tests upload too, never take away: at least this bundle.
    let after = cachet_api::ORPHAN_BYTES.load(std::sync::atomic::Ordering::Relaxed);
    assert!(after >= before + bundle.to_canonical_bytes().len() as u64);
}

#[tokio::test]
async fn wallet_balances_track_the_lifecycle() {
    let app = app();
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Treasury", "amount": 1000}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();
    send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/transfers"),
            json!({"amount": 300, "recipient": "account:1"}),
        ),
    )
    .await;

    let (status, wallet) = send(
        &app,
        Request::get("/api/v1/wallet").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let accounts = wallet.as_array().unwrap();
    let account0 = accounts.iter().find(|a| a["account"] == 0).unwrap();
    let account1 = accounts.iter().find(|a| a["account"] == 1).unwrap();
    assert_eq!(account0["holdings"][0]["amount"], 700);
    assert_eq!(account1["holdings"][0]["amount"], 300);
}

#[tokio::test]
async fn asset_events_list_public_history_without_transfers() {
    let app = app();
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Storied", "amount": 500}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();
    send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/transfers"),
            json!({"amount": 100, "recipient": "account:1"}),
        ),
    )
    .await;
    send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/burns"),
            json!({"amount": 50}),
        ),
    )
    .await;

    let (status, events) = send(
        &app,
        Request::get(format!("/api/v1/assets/{asset_id}/events"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let events = events.as_array().unwrap();
    // Issuance and burn are public; the transfer must NOT appear.
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["kind"], "issuance");
    assert_eq!(events[0]["amount"], 500);
    assert_eq!(events[1]["kind"], "burn");
    assert_eq!(events[1]["amount"], 50);
}

#[tokio::test]
async fn read_only_mode_blocks_mutations_but_not_reads() {
    let app = read_only_app();

    let (status, chain) = send(
        &app,
        Request::get("/api/v1/chain").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(chain["read_only"], true);

    let (status, body) = send(
        &app,
        post_json("/api/v1/assets", json!({"description": "X", "amount": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/read-only-mode"
    );

    // Metadata upload stays open, FULL bundles included: community mints
    // carry names, descriptions and images. The abuse bound is the
    // chain-anchored garbage collector plus the upload throttles, not a
    // read-only refusal.
    let (status, _) = send(&app, post_json("/api/v1/metadata", json!({"name": "X"}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = send(
        &app,
        post_json(
            "/api/v1/metadata",
            json!({
                "name": "X",
                "description": "a community asset",
                "image_data_uri": "data:image/png;base64,iVBORw0KGgo="
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _) = send(
        &app,
        Request::get("/api/v1/assets").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn purged_bytes_are_gone_and_cannot_come_back() {
    use cachet_index::{MetadataStore, ModerationKind};
    let store = Arc::new(cachet_index::MemoryMetadataStore::new());
    let app = cachet_api::router(
        Arc::new(InMemoryChain::new()),
        Some(store.clone()),
        false,
        None,
    );

    let upload = json!({"name": "Must Not Stay", "description": "bytes an operator cannot keep"});
    let (status, meta) = send(&app, post_json("/api/v1/metadata", upload.clone())).await;
    assert_eq!(status, StatusCode::CREATED);
    let sha = meta["sha256"].as_str().unwrap().to_owned();
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(&sha, &mut bytes).unwrap();

    // What the admin purge does, through the store: hide, then delete.
    store
        .moderation_hide(ModerationKind::Bundle, &bytes, Some("purged"))
        .await
        .unwrap();
    assert!(store.delete(bytes).await.unwrap());
    assert!(store.get(bytes).await.unwrap().is_none(), "bytes are gone");

    // Distribution answers 410, as for any hidden bundle...
    let (status, _) = send(
        &app,
        Request::get(format!("/api/v1/metadata/{sha}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::GONE);

    // ...and the same bytes cannot be re-uploaded: refused before storage.
    let (status, body) = send(&app, post_json("/api/v1/metadata", upload)).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/hidden-by-operator"
    );
    assert!(store.get(bytes).await.unwrap().is_none(), "still gone");
}

#[tokio::test]
async fn admin_surface_is_absent_without_a_token() {
    // No CACHET_ADMIN_TOKEN in the environment → 404 on every method and
    // even with a (necessarily wrong) bearer token: indistinguishable
    // from not existing.
    let app = app();
    let (status, _) = send(
        &app,
        Request::get("/api/v1/admin/moderation")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &app,
        Request::post("/api/v1/admin/moderation")
            .header("authorization", "Bearer guess")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({"kind": "issuer", "key": "00aa"})).unwrap(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// The operator can pause minting through the instance: the relay and
/// uploads answer 503 with their own problem type, the public chain info
/// says so, and resuming restores the previous behaviour. Without the
/// token the switch does not exist.
#[tokio::test]
async fn the_operator_can_pause_and_resume_minting() {
    let app = admin_app();
    let admin_put = |paused: bool| {
        Request::put("/api/v1/admin/pause")
            .header(header::CONTENT_TYPE, "application/json")
            .header("authorization", format!("Bearer {ADMIN_TOKEN}"))
            .body(Body::from(
                json!({"paused": paused, "reason": "spam wave"}).to_string(),
            ))
            .unwrap()
    };

    // Open by default, and the switch needs the token.
    let (status, chain) = send(
        &app,
        Request::get("/api/v1/chain").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(chain["mints_paused"], false);
    let (status, _) = send(
        &app,
        Request::put("/api/v1/admin/pause")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"paused": true}).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "no token: the surface does not exist"
    );

    // Pause: relay and upload refuse, chain info says so.
    let (status, body) = send(&app, admin_put(true)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["paused"], true);
    assert_eq!(body["reason"], "spam wave");
    let (status, chain) = send(
        &app,
        Request::get("/api/v1/chain").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(chain["mints_paused"], true);
    let (status, body) = send(
        &app,
        post_json("/api/v1/relay", json!({"tx_hex": "not-hex"})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["type"], "https://cachetzec.com/problems/mints-paused");
    let (status, body) = send(
        &app,
        post_json(
            "/api/v1/metadata",
            json!({"name": "Paused", "description": null}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["type"], "https://cachetzec.com/problems/mints-paused");
    let (status, body) = send(
        &app,
        Request::get("/api/v1/admin/pause")
            .header("authorization", format!("Bearer {ADMIN_TOKEN}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["paused"], true);

    // Resume: back to ordinary validation.
    let (status, _) = send(&app, admin_put(false)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(
        &app,
        post_json("/api/v1/relay", json!({"tx_hex": "not-hex"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, chain) = send(
        &app,
        Request::get("/api/v1/chain").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(chain["mints_paused"], false);
}

/// The circuit breaker: once a crowd has landed more relays than the
/// threshold, everything after answers 503 mints-paused, uploads too, the
/// chain info says so, the admin surface names the cause, and an operator
/// resume reopens at once.
#[tokio::test]
async fn a_relay_flood_trips_the_breaker_until_the_operator_resumes() {
    let app = breaker_app(3);
    // Four clients land a relay each: the fourth is one past the threshold.
    for client in 1..=4 {
        let (status, _) = send(&app, relay_from(client, LANDING_TX_HEX)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "landed");
    }
    let (status, body) = send(&app, relay_from(5, LANDING_TX_HEX)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["type"], "https://cachetzec.com/problems/mints-paused");
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .contains("paused by its operator"),
        "the pause keeps its own message, not the generic 5xx one"
    );
    let (status, _) = send(
        &app,
        post_json("/api/v1/metadata", json!({"name": "flood"})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "uploads pause too");
    assert_eq!(mints_paused(&app).await, true);
    let (status, body) = send(
        &app,
        Request::get("/api/v1/admin/pause")
            .header("authorization", format!("Bearer {ADMIN_TOKEN}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["paused"], true);
    assert!(body["reason"].as_str().unwrap().starts_with("auto:"));
    assert!(body["until"].as_u64().is_some());

    // The operator resumes: open again, window restarted.
    let (status, _) = send(
        &app,
        Request::put("/api/v1/admin/pause")
            .header(header::CONTENT_TYPE, "application/json")
            .header("authorization", format!("Bearer {ADMIN_TOKEN}"))
            .body(Body::from(json!({"paused": false}).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&app, relay_from(6, LANDING_TX_HEX)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "lands again");
}

/// What the node refuses counts for nothing: clients sending junk as fast
/// as their budgets allow, alone or as a crowd, leave the instance open,
/// and spend nothing of what they may land.
#[tokio::test]
async fn relays_the_node_refuses_never_trip_the_breaker() {
    let app = breaker_app(3);
    for client in 1..=5 {
        // Nine of the ten relays a client may send in a minute.
        for _ in 0..9 {
            let (status, body) = send(&app, relay_from(client, "00")).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(
                body["type"],
                "https://cachetzec.com/problems/rejected-by-node"
            );
        }
    }
    assert_eq!(mints_paused(&app).await, false, "45 refusals, threshold 3");
    let (status, _) = send(&app, relay_from(1, LANDING_TX_HEX)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "a real relay still lands");
}

/// One client lands its share of the window (a quarter of the threshold)
/// and no more: alone it never reaches the threshold, and past its share
/// it is the only one refused.
#[tokio::test]
async fn one_client_alone_never_trips_the_breaker() {
    // A share of three.
    let app = breaker_app(12);
    for _ in 0..3 {
        let (status, _) = send(&app, relay_from(1, LANDING_TX_HEX)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "within its share");
    }
    // The rest of its minute: refused before anything reaches the node.
    for _ in 0..7 {
        let (status, body) = send(&app, relay_from(1, LANDING_TX_HEX)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            body["type"],
            "https://cachetzec.com/problems/relay-budget-spent"
        );
        assert!(body["detail"].as_str().unwrap().contains("five minutes"));
    }
    assert_eq!(mints_paused(&app).await, false);
    let (status, _) = send(&app, relay_from(2, LANDING_TX_HEX)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "nobody else is held back");
}

/// Relays already waiting their turn when the breaker trips are refused,
/// not mined one after the other: a flood sent all at once lands one relay
/// past the threshold, like a flood sent one by one.
#[tokio::test]
async fn relays_queued_when_the_breaker_trips_are_refused() {
    let app = breaker_app(3);
    let sent: Vec<_> = (1..=8)
        .map(|client| {
            let app = app.clone();
            tokio::spawn(async move { send(&app, relay_from(client, LANDING_TX_HEX)).await.0 })
        })
        .collect();
    let mut statuses = Vec::new();
    for relay in sent {
        statuses.push(relay.await.unwrap());
    }
    let count = |wanted| statuses.iter().filter(|status| **status == wanted).count();
    assert_eq!(count(StatusCode::ACCEPTED), 4, "{statuses:?}");
    assert_eq!(count(StatusCode::SERVICE_UNAVAILABLE), 4, "{statuses:?}");
}

/// A client that hangs up once its relay has its turn does not take the
/// relay with it: the relay is mined, counted by the breaker and kept in
/// the client's share all the same.
#[tokio::test]
async fn a_relay_still_counts_when_its_client_hangs_up() {
    // A threshold of one: the second relay landed trips the breaker.
    let app = breaker_app(1);
    let mut hung_up = Box::pin(send(&app, relay_from(1, LANDING_TX_HEX)));
    // Polled once, the handler takes its turn, hands the relay to its own
    // task and waits for it; then the client is gone.
    let polled = std::future::poll_fn(|cx| std::task::Poll::Ready(hung_up.as_mut().poll(cx))).await;
    assert!(polled.is_pending(), "the relay is under way");
    drop(hung_up);

    // The next relay waits for that one's turn to end. The abandoned relay
    // landed and was counted, so this one, the second, trips the breaker
    // (and lands, like every relay that trips it)...
    let (status, _) = send(&app, relay_from(2, LANDING_TX_HEX)).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    // ...and the instance is paused.
    let (status, body) = send(&app, relay_from(3, LANDING_TX_HEX)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["type"], "https://cachetzec.com/problems/mints-paused");
}

/// The relay takes a body the size of the largest transaction it carries,
/// not a megabyte: past its cap it answers 413 with a problem document.
#[tokio::test]
async fn an_oversized_relay_body_is_refused_with_a_problem_document() {
    let app = read_only_app();
    let oversized = "00".repeat(cachet_api::RELAY_BODY_LIMIT_BYTES / 2 + 1);
    let (status, body) = send(
        &app,
        post_json("/api/v1/relay", json!({ "tx_hex": oversized })),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/payload-too-large"
    );
    assert!(body["detail"].as_str().unwrap().contains("262144 bytes"));

    // A swap-sized transaction is well within it: refused by the node
    // (this one is not a transaction), not by the size.
    let swap_sized = "00".repeat(96 * 1024);
    let (status, _) = send(
        &app,
        post_json("/api/v1/relay", json!({ "tx_hex": swap_sized })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// The relay budget refuses the eleventh relay of a minute from one
/// client with a distinct problem type, before the request is even parsed.
#[tokio::test]
async fn relay_budget_refuses_the_eleventh_relay_of_a_minute() {
    let app = read_only_app();
    for _ in 0..10 {
        let (status, _) = send(
            &app,
            post_json("/api/v1/relay", json!({"tx_hex": "not-hex"})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "within budget: validated as usual"
        );
    }
    let (status, body) = send(
        &app,
        post_json("/api/v1/relay", json!({"tx_hex": "not-hex"})),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/relay-budget-spent"
    );
}

#[tokio::test]
async fn relay_validates_and_stays_open_in_read_only_mode() {
    // Bad hex is a validation error.
    let (status, _) = send(
        &read_only_app(),
        post_json("/api/v1/relay", json!({"tx_hex": "not-hex"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Read-only does NOT gate the relay (the instance signs nothing); the
    // in-memory backend then rejects it as unsupported, proving the
    // request reached the chain boundary rather than a 403.
    let (status, body) = send(
        &read_only_app(),
        post_json("/api/v1/relay", json!({"tx_hex": "deadbeef"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/rejected-by-node"
    );
}

#[tokio::test]
async fn finalized_asset_conflicts_on_reissue() {
    let app = app();
    send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "One-shot", "amount": 5, "finalize": true}),
        ),
    )
    .await;

    let (status, body) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "One-shot", "amount": 1}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/asset-finalized"
    );
}

#[tokio::test]
async fn batch_mints_several_assets_in_one_transaction() {
    let app = app();
    let (status, body) = send(
        &app,
        post_json(
            "/api/v1/assets/batch",
            json!({"items": [
                {"description": "Edition A", "amount": 1, "finalize": true},
                {"description": "Edition B", "amount": 1, "finalize": true},
                {"description": "Edition C", "amount": 10}
            ]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let asset_ids = body["asset_ids"].as_array().unwrap();
    assert_eq!(asset_ids.len(), 3);
    let txid = body["txid"].as_str().unwrap();
    assert_eq!(txid.len(), 64);

    // Every asset is readable and its history carries the SAME txid.
    for (index, asset_id) in asset_ids.iter().enumerate() {
        let asset_id = asset_id.as_str().unwrap();
        let (status, asset) = send(
            &app,
            Request::get(format!("/api/v1/assets/{asset_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(asset["finalized"], index < 2);

        let (_, events) = send(
            &app,
            Request::get(format!("/api/v1/assets/{asset_id}/events"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(events[0]["txid"], txid);
    }
}

#[tokio::test]
async fn batch_rejects_duplicates_and_bad_sizes() {
    let app = app();
    let (status, _) = send(
        &app,
        post_json(
            "/api/v1/assets/batch",
            json!({"items": [
                {"description": "Twin", "amount": 1},
                {"description": "Twin", "amount": 2}
            ]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = send(
        &app,
        post_json("/api/v1/assets/batch", json!({"items": []})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn batch_is_gated_in_read_only_mode() {
    let (status, body) = send(
        &read_only_app(),
        post_json(
            "/api/v1/assets/batch",
            json!({"items": [{"description": "X", "amount": 1}]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/read-only-mode"
    );
}

#[tokio::test]
async fn description_resolution_verifies_the_preimage() {
    let app = app();
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Provable", "amount": 7}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();

    // A wrong preimage is rejected: the registry cannot be lied to.
    let (status, body) = send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/description"),
            json!({"description": "Forged"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["detail"].as_str().unwrap().contains("commitment"));

    // The true preimage verifies (idempotently).
    let (status, resolved) = send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/description"),
            json!({"description": "Provable"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resolved["description"], "Provable");
    assert_eq!(resolved["name_source"], "free_text");
}

#[tokio::test]
async fn description_resolution_stays_open_in_read_only_mode() {
    // Resolution is a verification act, not an issuance act: a public
    // read-only registry must keep accepting provable preimages.
    let chain = Arc::new(InMemoryChain::new());
    let writable = cachet_api::router(
        chain.clone(),
        Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        false,
        None,
    );
    let (_, issued) = send(
        &writable,
        post_json(
            "/api/v1/assets",
            json!({"description": "Shared", "amount": 1}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();

    let read_only = cachet_api::router(
        chain,
        Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        true,
        None,
    );
    let (status, _) = send(
        &read_only,
        post_json(
            &format!("/api/v1/assets/{asset_id}/description"),
            json!({"description": "Shared"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn assets_carry_their_issuer_and_collections_group_them() {
    let app = app();
    send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Solo A", "amount": 3}),
        ),
    )
    .await;
    send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Solo B", "amount": 4, "finalize": true}),
        ),
    )
    .await;

    let (_, assets) = send(
        &app,
        Request::get("/api/v1/assets").body(Body::empty()).unwrap(),
    )
    .await;
    let issuer = assets[0]["issuer"].as_str().unwrap();
    assert_eq!(issuer.len(), 66); // 33 bytes, ZIP 227 canonical encoding
    assert_eq!(assets[1]["issuer"], issuer);

    let (status, collections) = send(
        &app,
        Request::get("/api/v1/collections")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(collections.as_array().unwrap().len(), 1);
    assert_eq!(collections[0]["issuer"], issuer);
    assert_eq!(collections[0]["asset_count"], 2);
    assert_eq!(collections[0]["total_supply"], 7);
    assert_eq!(collections[0]["finalized_count"], 1);
}

#[tokio::test]
async fn wallet_is_private_in_read_only_mode() {
    // A public read-only instance must not broadcast the operator's
    // shielded balances.
    let (status, body) = send(
        &read_only_app(),
        Request::get("/api/v1/wallet").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/read-only-mode"
    );
}

#[tokio::test]
async fn operator_denylist_hides_bundles_without_touching_the_chain() {
    // Build the app with a handle on the store so the test can act as the
    // operator's denylist.
    let store = Arc::new(cachet_index::MemoryMetadataStore::new());
    let app = cachet_api::router(
        Arc::new(InMemoryChain::new()),
        Some(store.clone()),
        false,
        None,
    );

    let (_, meta) = send(
        &app,
        post_json("/api/v1/metadata", json!({"name": "Edgy Art"})),
    )
    .await;
    let sha = meta["sha256"].as_str().unwrap().to_owned();
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": meta["chain_description"], "amount": 1}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();

    // Served before moderation.
    let (status, _) = send(
        &app,
        Request::get(format!("/api/v1/metadata/{sha}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The operator hides the bundle: distribution stops with an explicit
    // problem type...
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(&sha, &mut bytes).unwrap();
    store.hide(bytes);
    for path in [
        format!("/api/v1/metadata/{sha}"),
        format!("/api/v1/metadata/{sha}/image"),
    ] {
        let (status, body) = send(&app, Request::get(path).body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(
            body["type"],
            "https://cachetzec.com/problems/hidden-by-operator"
        );
    }

    // ...but the chain facts are untouched: the asset still exists with
    // its exact supply.
    let (status, asset) = send(
        &app,
        Request::get(format!("/api/v1/assets/{asset_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(asset["total_supply"], 1);
}

/// Signed snapshots: 503 without an operator key; with one, the envelope
/// verifies by the documented procedure and reflects the registry.
#[tokio::test]
async fn snapshot_signed_and_verifiable() {
    use base64::Engine as _;
    use ed25519_dalek::Verifier;
    use sha2::Digest;

    // Without a key the endpoint is honestly unavailable.
    let keyless = app();
    let (status, body) = send(
        &keyless,
        Request::get("/api/v1/snapshot")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body["type"],
        "https://cachetzec.com/problems/not-configured"
    );

    // With a key: mint one asset, snapshot, verify.
    let key = cachet_api::snapshot::signing_key_from_hex(&"22".repeat(32)).unwrap();
    let app = cachet_api::router(
        Arc::new(InMemoryChain::new()),
        Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        false,
        Some(Arc::new(key)),
    );
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Snapshot Me", "amount": 3}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap();

    let (status, envelope) = send(
        &app,
        Request::get("/api/v1/snapshot")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 1. payload hashes to sha256
    let payload_bytes = base64::engine::general_purpose::STANDARD
        .decode(envelope["payload"].as_str().unwrap())
        .unwrap();
    let sha256: [u8; 32] = sha2::Sha256::digest(&payload_bytes).into();
    assert_eq!(hex::encode(sha256), envelope["sha256"].as_str().unwrap());

    // 2. signature verifies over the domain-separated hash
    let public = ed25519_dalek::VerifyingKey::from_bytes(
        &<[u8; 32]>::try_from(hex::decode(envelope["public_key"].as_str().unwrap()).unwrap())
            .unwrap(),
    )
    .unwrap();
    let signature = ed25519_dalek::Signature::from_bytes(
        &<[u8; 64]>::try_from(hex::decode(envelope["signature"].as_str().unwrap()).unwrap())
            .unwrap(),
    );
    let mut message = b"cachet-snapshot-v1".to_vec();
    message.extend_from_slice(&sha256);
    public
        .verify(&message, &signature)
        .expect("signature verifies");

    // 3. the payload reflects the registry
    let payload: Value = serde_json::from_slice(&payload_bytes).unwrap();
    assert_eq!(payload["version"], 1);
    let assets = payload["assets"].as_array().unwrap();
    let entry = assets
        .iter()
        .find(|a| a["asset_id"] == asset_id)
        .expect("minted asset is in the snapshot");
    assert_eq!(entry["total_supply"], 3);
}

/// Like `send`, with the response headers.
async fn send_with_headers(
    app: &Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, headers, body)
}

async fn mint_three(app: &Router) {
    for (description, amount, finalize) in [
        ("First", 10, false),
        ("Second", 20, true),
        ("Third", 30, false),
    ] {
        send(
            app,
            post_json(
                "/api/v1/assets",
                json!({"description": description, "amount": amount, "finalize": finalize}),
            ),
        )
        .await;
    }
}

#[tokio::test]
async fn listing_is_cut_into_pages_and_says_how_many_there_are() {
    let app = app();
    mint_three(&app).await;

    let (status, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?limit=1&offset=1")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page = body.as_array().unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0]["description"], "Second");
    assert_eq!(headers["x-registry-count"], "3");
    assert_eq!(headers["x-total-count"], "3");

    // Past the end: an empty page, not an error, and the totals still stand.
    let (status, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?limit=5&offset=40")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.as_array().unwrap().is_empty());
    assert_eq!(headers["x-total-count"], "3");

    // `limit=0` is how a caller asks for the counts alone.
    let (_, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?limit=0")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(body.as_array().unwrap().is_empty());
    assert_eq!(headers["x-registry-count"], "3");
}

#[tokio::test]
async fn listing_filters_narrow_the_total_not_the_registry_count() {
    let app = app();
    mint_three(&app).await;

    let (_, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?q=SECO")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let list = body.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["description"], "Second");
    assert_eq!(headers["x-total-count"], "1");
    assert_eq!(headers["x-registry-count"], "3");

    let (_, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?supply=sealed")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(headers["x-total-count"], "1");
    assert_eq!(body[0]["finalized"], true);

    let (_, headers, _) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?supply=open")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(headers["x-total-count"], "2");

    // One issuer minted everything here: its key keeps all three, an
    // unknown key keeps none.
    let (_, _, all) = send_with_headers(
        &app,
        Request::get("/api/v1/assets").body(Body::empty()).unwrap(),
    )
    .await;
    let issuer = all[0]["issuer"].as_str().unwrap().to_owned();
    let (_, headers, _) = send_with_headers(
        &app,
        Request::get(format!("/api/v1/assets?issuer={issuer}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(headers["x-total-count"], "3");
    let (_, headers, _) = send_with_headers(
        &app,
        Request::get(format!("/api/v1/assets?issuer={}", "ab".repeat(33)))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(headers["x-total-count"], "0");

    // An unknown value is refused rather than silently ignored.
    let response = app
        .clone()
        .oneshot(
            Request::get("/api/v1/assets?supply=everything")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unchanged_listing_answers_not_modified() {
    let app = app();
    mint_three(&app).await;

    let (status, headers, _) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?limit=2")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    let tag = headers[header::ETAG].to_str().unwrap().to_owned();
    assert!(tag.starts_with("W/\""));

    let (status, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?limit=2")
            .header(header::IF_NONE_MATCH, &tag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert_eq!(body, Value::Null);
    assert_eq!(headers[header::ETAG].to_str().unwrap(), tag);
    assert_eq!(headers["x-total-count"], "3");

    // A compressing proxy may hand the tag back decorated.
    let decorated = format!(
        "{}-gzip\"",
        tag.trim_start_matches("W/").trim_end_matches('"')
    );
    let (status, _, _) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?limit=2")
            .header(header::IF_NONE_MATCH, decorated)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);

    // A new asset changes the first page: the old tag no longer holds.
    send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Fourth", "amount": 1}),
        ),
    )
    .await;
    let (status, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/assets?limit=2")
            .header(header::IF_NONE_MATCH, &tag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body[0]["description"], "Fourth");
    assert_ne!(headers[header::ETAG].to_str().unwrap(), tag);

    let (status, headers, _) = send_with_headers(
        &app,
        Request::get("/api/v1/collections")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tag = headers[header::ETAG].to_str().unwrap().to_owned();
    let (status, _, _) = send_with_headers(
        &app,
        Request::get("/api/v1/collections")
            .header(header::IF_NONE_MATCH, tag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn an_issuer_that_is_not_a_key_is_refused() {
    let (status, body) = send(
        &app(),
        Request::get("/api/v1/assets?issuer=not-hex")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["detail"].as_str().unwrap().contains("issuer"));

    // Hex, but not the length of a key.
    let (status, _) = send(
        &app(),
        Request::get("/api/v1/assets?issuer=ab")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_query_that_does_not_parse_is_a_problem_document() {
    for uri in [
        "/api/v1/assets?supply=everything",
        "/api/v1/assets?offset=-1",
        "/api/v1/kept?limit=many",
    ] {
        let response = app()
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/problem+json",
            "{uri}"
        );
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body["detail"].as_str().unwrap().contains("invalid query"));
    }
}

#[tokio::test]
async fn a_backend_without_a_journal_keeps_nothing() {
    let app = app();
    let (status, headers, body) = send_with_headers(
        &app,
        Request::get("/api/v1/kept").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.as_array().unwrap().is_empty());
    assert_eq!(headers["x-total-count"], "0");

    let (status, _) = send(
        &app,
        Request::get(format!("/api/v1/kept/{}", "11".repeat(32)))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = send(
        &app,
        Request::get("/api/v1/kept/not-an-id")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// A transaction decodes to what it published: the issuance (asset,
/// units, seal) and the burns. Malformed ids are a 400, unknown ones a
/// 404 with their own problem type.
#[tokio::test]
async fn a_transaction_decodes_to_its_public_zsa_content() {
    let app = app();
    let (_, issued) = send(
        &app,
        post_json(
            "/api/v1/assets",
            json!({"description": "Decode Me", "amount": 40, "finalize": true}),
        ),
    )
    .await;
    let asset_id = issued["asset_id"].as_str().unwrap().to_owned();
    let issue_txid = issued["txid"].as_str().unwrap().to_owned();

    let (status, decoded) = send(
        &app,
        Request::get(format!("/api/v1/transactions/{issue_txid}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(decoded["txid"], issue_txid);
    let action = &decoded["issuance"]["actions"][0];
    assert_eq!(action["asset_id"], asset_id);
    assert_eq!(action["amount"], 40);
    assert_eq!(action["finalize"], true);
    assert_eq!(decoded["burns"].as_array().unwrap().len(), 0);

    let (_, burned) = send(
        &app,
        post_json(
            &format!("/api/v1/assets/{asset_id}/burns"),
            json!({"amount": 15}),
        ),
    )
    .await;
    let burn_txid = burned["txid"].as_str().unwrap().to_owned();
    let (status, decoded) = send(
        &app,
        Request::get(format!("/api/v1/transactions/{burn_txid}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(decoded["issuance"].is_null());
    assert_eq!(decoded["burns"][0]["asset_id"], asset_id);
    assert_eq!(decoded["burns"][0]["amount"], 15);

    let (status, problem) = send(
        &app,
        Request::get(format!("/api/v1/transactions/{}", "ab".repeat(32)))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        problem["type"],
        "https://cachetzec.com/problems/unknown-transaction"
    );
    let (status, _) = send(
        &app,
        Request::get("/api/v1/transactions/not-a-txid")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// The swap board carries the three messages and keeps each one for its
/// party: anyone reads offers, only the maker reads the take, only the
/// taker reads the countersignature, and a held offer cannot be taken twice.
#[tokio::test]
async fn the_swap_board_carries_a_swap_between_two_parties() {
    let app = app();
    let fixture = cachet_swap::testing::setup();
    let offer = serde_json::to_string(&fixture.offer).unwrap();
    // A real answer to that offer: the whole swap, proved and signed.
    let (real_take, _) = cachet_swap::take(
        &fixture.offer,
        &fixture.taker_inputs,
        cachet_swap::testing::address(&fixture.taker_key),
        orchard::keys::FullViewingKey::from(&fixture.taker_key)
            .to_ovk(orchard::keys::Scope::External),
        zcash_protocol::consensus::BlockHeight::from_u32(100),
        rand::rngs::OsRng,
    )
    .unwrap();
    let with_token = |builder: axum::http::request::Builder, token: &str| {
        builder.header("x-swap-token", token.to_owned())
    };

    // Nonsense is refused before it is listed.
    let (status, _) = send(
        &app,
        post_json("/api/v1/swaps", json!({"offer": "{\"version\":1}"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A real offer is listed for anyone.
    let (status, posted) = send(&app, post_json("/api/v1/swaps", json!({"offer": offer}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = posted["id"].as_str().unwrap().to_owned();
    let maker = posted["maker_token"].as_str().unwrap().to_owned();
    let (_, listed) = send(
        &app,
        Request::get("/api/v1/swaps").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(listed[0]["id"], id);
    assert_eq!(listed[0]["status"], "open");
    assert_eq!(listed[0]["give_amount"], 5);
    assert_eq!(listed[0]["want_amount"], 30);
    let (_, one) = send(
        &app,
        Request::get(format!("/api/v1/swaps/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(one["offer"], offer);

    // A take that is not a real answer to the offer never holds it.
    let junk = json!({"version": 1, "tx": "00", "maker_action": 0, "alpha": "00"}).to_string();
    let (status, _) = send(
        &app,
        post_json(&format!("/api/v1/swaps/{id}/take"), json!({"take": junk})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A real take holds it: a second taker is turned away.
    let take = serde_json::to_string(&real_take).unwrap();
    let (status, taken) = send(
        &app,
        post_json(&format!("/api/v1/swaps/{id}/take"), json!({"take": take})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let taker = taken["taker_token"].as_str().unwrap().to_owned();
    let (status, problem) = send(
        &app,
        post_json(&format!("/api/v1/swaps/{id}/take"), json!({"take": take})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        problem["type"],
        "https://cachetzec.com/problems/swap-unavailable"
    );
    let (_, listed) = send(
        &app,
        Request::get("/api/v1/swaps").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(listed.as_array().unwrap().len(), 0);

    // Only the maker reads the take.
    let read_take = |token: &str| {
        with_token(Request::get(format!("/api/v1/swaps/{id}/take")), token)
            .body(Body::empty())
            .unwrap()
    };
    let (status, _) = send(&app, read_take(&taker)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, envelope) = send(&app, read_take(&maker)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(envelope["take"], take);

    // The maker can release a take it refuses: the offer reopens at once.
    let release = |token: &str| {
        with_token(Request::delete(format!("/api/v1/swaps/{id}/take")), token)
            .body(Body::empty())
            .unwrap()
    };
    let (status, _) = send(&app, release(&taker)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "only the maker releases");
    let (status, _) = send(&app, release(&maker)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, listed) = send(
        &app,
        Request::get("/api/v1/swaps").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    let (status, taken) = send(
        &app,
        post_json(&format!("/api/v1/swaps/{id}/take"), json!({"take": take})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let taker = taken["taker_token"].as_str().unwrap().to_owned();
    let (_, envelope) = send(&app, read_take(&maker)).await;
    let taken_at = envelope["taken_at"].as_i64().unwrap();

    // The maker answers that take; only the taker reads the answer.
    let signature = json!({"version": 1, "signature": "00"}).to_string();
    let countersign = |token: &str, at: i64| {
        with_token(
            Request::post(format!("/api/v1/swaps/{id}/countersignature")),
            token,
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"countersignature": signature, "taken_at": at}).to_string(),
        ))
        .unwrap()
    };
    let (status, _) = send(&app, countersign(&taker, taken_at)).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "the taker cannot answer for the maker"
    );
    let (status, _) = send(&app, countersign(&maker, taken_at - 1)).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "an answer to another take is refused"
    );
    let (status, _) = send(&app, countersign(&maker, taken_at)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let read_signature = |token: &str| {
        with_token(
            Request::get(format!("/api/v1/swaps/{id}/countersignature")),
            token,
        )
        .body(Body::empty())
        .unwrap()
    };
    let (status, _) = send(&app, read_signature(&maker)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, answer) = send(&app, read_signature(&taker)).await;
    assert_eq!(answer["countersignature"], signature);

    // The taker reports it done; the offer is closed.
    let (status, _) = send(
        &app,
        with_token(Request::delete(format!("/api/v1/swaps/{id}")), &taker)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, one) = send(
        &app,
        Request::get(format!("/api/v1/swaps/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(one["status"], "closed");
}

/// A countersigned offer is linked to its transaction only once the chain
/// holds that very transaction: the registry reads the id from the take,
/// and the transaction's page then names the offer it filled.
#[tokio::test]
async fn a_swap_that_lands_is_linked_to_the_offer_it_filled() {
    let chain = Arc::new(InMemoryChain::new());
    let store = Arc::new(cachet_index::MemoryMetadataStore::new());
    let app = cachet_api::router(chain.clone(), Some(store.clone()), false, None);
    let fixture = cachet_swap::testing::setup();
    let offer = serde_json::to_string(&fixture.offer).unwrap();
    let (real_take, _) = cachet_swap::take(
        &fixture.offer,
        &fixture.taker_inputs,
        cachet_swap::testing::address(&fixture.taker_key),
        orchard::keys::FullViewingKey::from(&fixture.taker_key)
            .to_ovk(orchard::keys::Scope::External),
        zcash_protocol::consensus::BlockHeight::from_u32(100),
        rand::rngs::OsRng,
    )
    .unwrap();
    let txid = cachet_swap::take_txid(&real_take).unwrap();

    let (_, posted) = send(&app, post_json("/api/v1/swaps", json!({"offer": offer}))).await;
    let id = posted["id"].as_str().unwrap().to_owned();
    let maker = posted["maker_token"].as_str().unwrap().to_owned();
    let take = serde_json::to_string(&real_take).unwrap();
    let (status, _) = send(
        &app,
        post_json(&format!("/api/v1/swaps/{id}/take"), json!({"take": take})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, envelope) = send(
        &app,
        Request::get(format!("/api/v1/swaps/{id}/take"))
            .header("x-swap-token", maker.clone())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let taken_at = envelope["taken_at"].as_i64().unwrap();
    let signature = json!({"version": 1, "signature": "00"}).to_string();
    let (status, _) = send(
        &app,
        Request::post(format!("/api/v1/swaps/{id}/countersignature"))
            .header("x-swap-token", maker.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"countersignature": signature, "taken_at": taken_at}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Countersigned but not on chain: nothing is claimed yet.
    cachet_api::swaps::confirm_fills(store.as_ref(), chain.as_ref()).await;
    let (_, one) = send(
        &app,
        Request::get(format!("/api/v1/swaps/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(one["status"], "countersigned");

    // Another transaction landing proves nothing about this offer.
    let other: cachet_domain::TxId = "ab".repeat(32).parse().unwrap();
    chain.mine_shielded(other, 7);
    let (_, unrelated) = send(
        &app,
        Request::get(format!("/api/v1/transactions/{}", "ab".repeat(32)))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(unrelated["swap"].is_null());

    // The very transaction the maker countersigned lands: its page names
    // the offer, and the offer is closed on the chain's word.
    chain.mine_shielded(txid.parse().unwrap(), 8);
    let (status, tx) = send(
        &app,
        Request::get(format!("/api/v1/transactions/{txid}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tx["swap"]["offer_id"], id);
    assert_eq!(tx["swap"]["give_amount"], 5);
    assert_eq!(tx["swap"]["want_amount"], 30);
    let (_, one) = send(
        &app,
        Request::get(format!("/api/v1/swaps/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(one["status"], "closed");
}

/// The board lists an offer only on a recent root of the chain, takes it off
/// before takers' wallets lose that root, and refuses a take once they have.
#[tokio::test]
async fn the_swap_board_holds_offers_to_the_chains_recent_roots() {
    let chain = Arc::new(InMemoryChain::new());
    let app = cachet_api::with_health(cachet_api::router(
        chain.clone(),
        Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
        false,
        None,
    ));
    let fixture = cachet_swap::testing::setup();
    let offer = serde_json::to_string(&fixture.offer).unwrap();
    let anchor: [u8; 32] = hex::decode(&fixture.offer.anchor)
        .unwrap()
        .try_into()
        .unwrap();
    let roots =
        |tip: u64, root: [u8; 32]| Some(cachet_chain::RecentAnchors::new(tip, [(500, root)]));
    let listed = |app: Router| async move {
        let (_, listed) = send(
            &app,
            Request::get("/api/v1/swaps").body(Body::empty()).unwrap(),
        )
        .await;
        listed.as_array().unwrap().len()
    };

    // An anchor the chain never had: refused before it is listed.
    chain.set_recent_anchors(roots(500, [7; 32]));
    let (status, _) = send(&app, post_json("/api/v1/swaps", json!({"offer": offer}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The root of a block the cached answer predates (the maker's own
    // funding block, just mined): asked of the node again, then listed.
    chain.set_recent_anchors_after_refresh(cachet_chain::RecentAnchors::new(500, [(500, anchor)]));
    let (status, posted) = send(&app, post_json("/api/v1/swaps", json!({"offer": offer}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = posted["id"].as_str().unwrap().to_owned();
    assert_eq!(listed(app.clone()).await, 1);

    // 95 blocks on: off the board, and its maker is told so.
    chain.set_recent_anchors(roots(595, anchor));
    assert_eq!(listed(app.clone()).await, 0);
    let (_, one) = send(
        &app,
        Request::get(format!("/api/v1/swaps/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(one["status"], "stale");

    // 100 blocks on, no wallet can build on it: a take is refused unread.
    chain.set_recent_anchors(Some(cachet_chain::RecentAnchors::new(
        600,
        [(600, [9; 32])],
    )));
    let take = json!({"version": 1, "tx": "00", "maker_action": 0, "alpha": "00"}).to_string();
    let (status, problem) = send(
        &app,
        post_json(&format!("/api/v1/swaps/{id}/take"), json!({"take": take})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        problem["detail"]
            .as_str()
            .unwrap()
            .contains("anchor is too old"),
        "{problem}"
    );
}

/// Proof checks are bounded across every client: with none free, a take is
/// told to retry (503 `busy`) before any of its proof is looked at.
#[tokio::test]
async fn a_take_is_told_to_retry_when_proof_checks_are_at_capacity() {
    let app = cachet_api::router_with(cachet_api::RouterOptions {
        proof_checks: Some(0),
        ..cachet_api::RouterOptions::from_env(
            Arc::new(InMemoryChain::new()),
            Some(Arc::new(cachet_index::MemoryMetadataStore::new())),
            false,
            None,
        )
    });
    let fixture = cachet_swap::testing::setup();
    let offer = serde_json::to_string(&fixture.offer).unwrap();
    let (status, posted) = send(&app, post_json("/api/v1/swaps", json!({"offer": offer}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = posted["id"].as_str().unwrap().to_owned();

    let take = json!({"version": 1, "tx": "00", "maker_action": 0, "alpha": "00"}).to_string();
    let (status, problem) = send(
        &app,
        post_json(&format!("/api/v1/swaps/{id}/take"), json!({"take": take})),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(problem["type"], "https://cachetzec.com/problems/busy");
    assert!(
        problem["detail"].as_str().unwrap().contains("retry"),
        "its own message, not the generic 5xx one: {problem}"
    );
}

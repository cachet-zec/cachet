# Cachet registry — metadata format (v1)

How Cachet binds rich off-chain metadata to a ZSA asset. ZIP 227 derives
the asset id from the issuer key and the hash of an asset description; the
chain carries that hash, never the description itself, and wallets must
look the description up out of band. The description is a short envelope;
everything else lives in a **content-addressed bundle** whose hash is
sealed into that description — so integrity is verifiable by anyone,
forever, and no registry has to be trusted for more than availability.

## Asset description envelope

Committed at issuance (as its hash), immutable, participates in the asset
id:

```json
{ "v": 1, "name": "Zcon Ticket 2027", "sha256": "<hex sha-256 of the bundle bytes>" }
```

- `name`: display name, ≤ 120 bytes.
- `sha256`: hash of the metadata bundle's exact stored bytes.
- The whole description is 1 to 512 bytes. ZIP 227 sets no upper limit;
  this cap is Cachet's, so the envelope stays small enough to type, scan
  or paste.
- Descriptions that don't parse as this envelope are treated as free text.

## Metadata bundle

A JSON document stored content-addressed (key = SHA-256 of its bytes):

```json
{
  "v": 1,
  "name": "Zcon Ticket 2027",
  "description": "Admits one, shielded.",
  "image_data_uri": "data:image/png;base64,…",
  "external_url": "https://example.com"
}
```

- `name`: ≤ 120 bytes. `description`: optional, ≤ 4096 bytes.
- `image_data_uri`: optional; png/jpeg/webp/gif only (SVG excluded — it can
  script), ≤ 256 KB as a data URI (about 190 KB of image); the decoded
  bytes MUST start with the file signature of the declared format (a
  registry checks the head without decoding the image). Served by the registry at
  `GET /api/v1/metadata/{sha256}/image` so consoles never fetch
  third-party origins (PRIVACY.md P5).
- Bundle bytes are byte-exact: `GET /api/v1/metadata/{sha256}` returns what
  was stored; re-hash to verify.
- A producer MAY resize or re-encode an image before sealing (the Cachet
  console does, above ~180 KB). It must do so **before** hashing: the
  commitment covers the bytes that will be served, so what a verifier
  re-hashes is what the issuer sealed.

## Retention: uploading is not publishing

A registry keeps a bundle only while a **resolved asset description**
references it. Cachet sweeps unreferenced bundles after a 30-minute grace
window, so an upload that never reaches the chain is not storage — it is
a staging slot.

The sequence that survives is: upload the bundle → mint the asset with
the returned description (`chain_description`) → resolve that description against the
asset. Miss the last step and the bundle is dropped within the hour;
re-uploading the identical bytes always restores the identical hash, so
recovery is possible for whoever still holds them.

Implementations MAY choose a different window, and SHOULD state it. What
they must not do is retain unreferenced uploads indefinitely: that is how
a content-addressed registry becomes free hosting.

## Verification rule

For any asset: parse its asset description → if a v1 envelope, fetch the
bundle by `sha256` from any registry → re-hash the bytes → compare. Match
⇒ the metadata (name, image, links) is exactly what the issuer sealed at
issuance. No match or no bundle ⇒ display the asset as unnamed; never
trust unverified metadata.

## Asset identity (ZIP 227)

An asset has several names, all derived from two public inputs: the
issuer's key (`issuer`, its 33-byte ZIP 227 encoding) and the exact
description bytes committed at issuance.

```
asset_desc_hash = BLAKE2b-256("ZSA-AssetDescCRH", description)
asset_digest    = BLAKE2b-512("ZSA-Asset-Digest", 0x00 || issuer || asset_desc_hash)
asset_id        = GroupHash^Pallas("z.cash:OrchardZSA", asset_digest)   (the Asset Base)
```

A note on ZIP 227's own terms: its **Asset Identifier** is the pair
`(issuer, asset_desc_hash)`; the 64-byte value is its **Asset UUID**
(`AssetUuid`; "ZSA-Asset-Digest" is only the BLAKE2b personalization,
and earlier drafts called it the Asset Digest, hence the field name);
and `asset_id` here is the 32-byte encoding of the **Asset Base**.

`asset_id` is what the chain, this API and the console URLs use. The
64-byte `asset_digest` (the Asset UUID) is the compact form ZIP 227
suggests wallets exchange (a QR code, for one).

Names are not identities. Two issuers can seal the same name, and ZIP 227
tells wallets not to display a description alone as an asset's name. A
client showing a sealed name should show the issuer key with it (the
reference console shows a short form of it next to every name) and
should warn when several assets carry the same name. The reference console derives all
three in the reader's browser and shows the digest and description hash
only once the id it derived matches the one requested, so none of them is
taken from the registry.

[`vectors/zip227-identity.json`](vectors/zip227-identity.json) lists
issuer/description pairs with all three values. They come from the stack
the public ZSA testnet verifies with; the reference implementation's tests
and the CI wasm smoke test recompute them, and the two hashes also match
Python's `hashlib.blake2b`. A wallet or explorer can check its own
derivation against them.

## Why no creator signature on the bundle

Some metadata conventions sign manifests with the issuance key because
their metadata can be revised after issuance. Cachet's envelope needs no
separate signature: the bundle hash
is inside the asset description, the description hash is inside the
asset id, and the asset id derivation is authenticated by the issuance
bundle's own ZIP 227 signature. The chain's signature already covers
every byte of the metadata, transitively. A second signature would only
add value for _mutable_ metadata — which this format deliberately does
not support.

## Listing: ordering is not moderation

`GET /api/v1/assets` returns every asset the registry knows, newest first.
Two optional parameters narrow what a client receives, and neither is a
moderation decision — the unfiltered listing is always the default and
always available:

```
GET /api/v1/assets?limit=5&resolved=true
```

`limit` keeps the newest N. `resolved=true` keeps only assets whose
description is known, so their name is attested rather than an id — what a
client wants when it intends to display names. On a chain where most
assets are script-minted with no description at all, the difference
between the two views is large; a client that means to show everything
should simply omit the parameter.

Clients mirroring, or keeping their searches to themselves, want neither:
ask for the whole listing.

A client showing a list asks for a page instead:

```
GET /api/v1/assets?limit=8&offset=16&q=ticket&supply=sealed&order=named_first
```

`offset` skips assets before the page. `q` keeps assets whose name or
description contains the text, or whose id or issuer key starts with it;
`issuer` keeps one issuance key; `supply` is `sealed` or `open`;
`order=named_first` puts sealed names first, then free-text labels, then
unnamed assets, chain order kept inside each group; `order=active` puts the
latest public event first (an issuance, a burn or a seal, at the height each
asset reports as `last_height`), assets without one last. Shielded transfers
are invisible to a registry and never count as activity. These are the caller's
view as well, never moderation. Three response headers carry what a pager
needs: `X-Registry-Count` (assets listed at all), `X-Total-Count` (assets
matching, before the page is cut) and `X-Unresolved-Count` (those among
them without a resolved description). `limit=0` returns the counts alone.

Listings carry an `ETag`. Sent back in `If-None-Match`, an unchanged
listing answers `304 Not Modified` with no body, which is what a client
polling for new assets gets most of the time.

## What outlives a chain reset

A test network can be reset by its operators, and a reset takes every asset
with it. A registry's journal of descriptions and its bundles are keyed by
asset id, not by chain, and survive. An asset id is derived from the
issuance key and the description (ZIP 227), so the same key issuing the same
description on the new chain is the same asset id again.

```
GET /api/v1/kept?limit=25&offset=0
GET /api/v1/kept/{asset_id}
```

The first lists descriptions held for assets the followed chain no longer
carries, sealed names first, with the total in `X-Total-Count`; the second
answers for one asset, and is `404` for an asset that is on chain. Entries
carry no supply and no issuer: those were chain facts. What the operator
withholds is left out, by description or by issuer; a registry only knows
the issuer of content it journaled while the asset was on chain. A client offering to mint one again should
load the bundle the envelope names, check it against the envelope's hash,
submit it unchanged, and refuse to sign unless the description it gets back
is the kept one to the character and the key derives the expected id.

## Permissionless description resolution

The chain stores only the description **hash**; the plaintext is known to
whoever the issuer gave it to. Anyone can teach a Cachet registry the
description of any on-chain asset:

```
POST /api/v1/assets/{asset_id}/description   { "description": "…" }
```

The registry recomputes the ZIP 227 personalized BLAKE2b-256
(`ZSA-AssetDescCRH`) and accepts the submission **only if it matches the
on-chain commitment** — so resolution needs no account, no signature and
no trust: a matching preimage is definitionally correct, and the registry
cannot be lied to. This endpoint stays open on read-only deployments.

## Operator moderation: availability, not truth

Bundles and description texts are distributed by a registry instance, so
its operator carries responsibility for what it serves. The moderation
model follows one rule: **a registry can withhold, it can never lie.**

```
cachet-server moderate list
cachet-server moderate hide-bundle <sha256> [reason]
cachet-server moderate unhide-bundle <sha256>
cachet-server moderate hide-description <asset_id> [reason]
cachet-server moderate unhide-description <asset_id>
cachet-server moderate hide-issuer <issuance_key> [reason]
cachet-server moderate unhide-issuer <issuance_key>
```

Hiding a bundle makes its endpoints answer `410 Gone` with problem type
`hidden-by-operator`; hiding a description makes the asset render as
unresolved. Every entry records a reason and a timestamp, and is
reversible. Nothing on chain changes: the asset, its supply and its
commitment are untouched, and any other registry can keep serving the
identical, self-verifying content. Moderation is a per-operator judgment,
exercised at the server (database access) or through an optional
token-gated HTTP admin surface, which answers 404 unless the operator
sets `CACHET_ADMIN_TOKEN`. The same surface carries a pause switch: while
set, the instance's relay and metadata uploads answer 503
(`mints-paused`) and `GET /api/v1/chain` reports `mints_paused: true`, so
clients can say so before proving anything. The chain is not involved.

## Names carry their provenance

The API labels every display name with its provenance (`name_source`:
`envelope` or `free_text`) so clients can render trust states honestly.
A description that is not a Cachet envelope is an issuer-chosen label:
displayed, but never as a verified name, per the anti-phishing display
rule ZIP 227 asks wallets to adopt. When that label is a JSON object in
another tool's format, the registry displays its `name` (bounded, with
control and bidirectional-override characters dropped) rather than the
whole document; it remains `free_text`, and the raw description is still
served for the identity check.

## Signed registry snapshots (v1)

`GET /api/v1/snapshot` exports everything the registry knows, sealed
under the operator's Ed25519 key so a mirror can serve the file offline
and any client can verify it came from the operator without trusting the
mirror:

```json
{
  "payload": "<base64 of the canonical payload JSON>",
  "sha256": "<hex sha-256 of the decoded payload bytes>",
  "signature": "<hex ed25519 signature>",
  "public_key": "<hex ed25519 public key>",
  "tip_height": 123,
  "asset_count": 42
}
```

The payload (`version`, `network`, `tip_height`, `assets[]` sorted by
asset id, each with `asset_id`, `issuer`, `total_supply`, `finalized`,
`description`) is deterministic: no timestamps, stable ordering — the
same chain state always produces byte-identical payloads, so snapshots
from independent mirrors can be compared byte for byte.

Verification, from the wire fields alone:

1. base64-decode `payload`; check `sha256(payload bytes)` equals `sha256`;
2. verify `signature` over `"cachet-snapshot-v1" || sha256-bytes` with
   `public_key` (Ed25519).

The operator's public key is published out of band (site, forum post);
`cachet-server --generate-snapshot-key` creates a keypair. Moderation
carries through honestly: withheld descriptions are absent from the
snapshot exactly as they are from the live API — a snapshot can
withhold, it can never lie, and the chain facts stay complete.

## Mirroring: verify a registry instead of believing it

Everything above exists so that a third party can hold a registry to
account without cooperating with it. `scripts/mirror.py` does exactly
that, in one command and with no dependencies:

```bash
python scripts/mirror.py                              # mirrors cachetzec.com
python scripts/mirror.py --api https://your.instance --out ./mirror
```

It downloads the signed snapshot, re-derives its digest locally, verifies
the Ed25519 signature when the `cryptography` package is available, then
fetches every bundle the snapshot's envelopes reference and re-hashes
each one against the commitment carried in the asset id. Bytes that do
not match are refused and the run exits non-zero; a `410` is recorded as
operator moderation, which is a different fact from a bundle being
missing. Re-running is idempotent and resumable — already-held bundles
are re-hashed, not re-downloaded.

The result is a directory that any instance can serve:

```
mirror/snapshot.json          the signed envelope, as served
mirror/payload.json           the decoded, deterministic payload
mirror/bundles/<sha256>.json  verified bundle bytes, named by their hash
mirror/cids.json              the IPFS CID of each bundle, derived from its hash
```

Two consequences worth stating plainly. A mirror needs no permission and
no trust: the operator cannot hand it altered content, because altered
content fails its hash. And a mirror must be taken _while the source is
up_ — the chain commits to bundle hashes, never to bundle bytes, so
content nobody mirrored disappears with the last instance that held it.

A mirror is also a way back. `scripts/restore.py --to <api>` sends one to
any running instance using only the public routes: bundles through
`POST /api/v1/metadata`, which stores bytes under their own hash, and
descriptions through `POST /api/v1/assets/{id}/description`, which the
target checks against the on-chain commitment. No database access and no
operator permission are involved, and nothing false can be restored. The
target learns which assets exist from the chain, so it must read the same
one.

## IPFS: addressable by construction

A bundle's commitment is a SHA-256 over its exact bytes. An IPFS CIDv1 for
a single raw block is a four-byte prefix followed by that same digest:

```
CID = "b" + base32lower( 0x01 0x55 0x12 0x20 || sha256 )     ("bafkrei...")
        version 1, codec raw, multihash sha2-256, 32 bytes
```

So every sealed bundle has an IPFS address that anyone can compute from the asset's sealed description, with nothing but arithmetic. Nothing is uploaded for that to hold, the envelope does
not change, and no gateway or pinning service enters the trust model. `scripts/mirror.py` writes them all to
`cids.json`, and with `--ipfs` stores each verified bundle on the caller's
own node and checks that the node answers with the derived address.

One condition: the bundle must be stored as ONE block. IPFS accepts blocks
up to 1 MiB and bundles are capped well below that, but a plain `ipfs add`
chunks at 256 KiB and would give a large bundle a different root. Use
`ipfs block put --cid-codec=raw --mhtype=sha2-256`, as the script does.

What this is not: a storage guarantee. IPFS keeps what somebody pins. It
widens who CAN hold the bytes; the chain still only commits to their hash.
The reference console does not fetch from public gateways, which would
show a third party who reads what.

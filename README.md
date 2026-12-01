<p align="center">
  <img src="docs/assets/readme-banner.png" alt="Cachet — issuance console &amp; verifiable registry for Zcash Shielded Assets" width="100%">
</p>

# Cachet

**An issuance console and verifiable registry for Zcash Shielded Assets.**

[![CI](https://github.com/cachet-zec/cachet/actions/workflows/ci.yml/badge.svg)](https://github.com/cachet-zec/cachet/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-dc9a76.svg)](LICENSE)

Cachet is where ZSAs are born and verified: mint an asset with metadata
cryptographically sealed into its id, browse a registry that anyone can
audit, let every visitor re-verify the metadata in their own browser, and
trade one asset for another in a single shielded transaction — while
balances and transfers stay shielded, as Zcash intends.

**Live instance:** [cachetzec.com](https://cachetzec.com)
(public ZSA testnet, read-only + browser minting)

**Working paper:** [cachetzec.com/cachet-whitepaper.pdf](https://cachetzec.com/cachet-whitepaper.pdf)
(measured claims only, PDF in [docs/whitepaper](docs/whitepaper), with
the [errata for v1.6](docs/whitepaper/README.md#errata-for-v16))

> **Honest scope.** ZSA (ZIPs 226/227) is not on Zcash mainnet and is not
> part of NU7. Mainnet has had a v6 transaction format since NU6.3
> (ZIP 229, Ironwood), but it carries no ZSA bundles: the ZSA-carrying v6
> Cachet builds is the one ZIP 230 specified, since withdrawn in favour of
> ZIP 229. That format lives on QEDIT's dedicated
> [public ZSA testnet](https://forum.zcashcommunity.com/t/feature-branch-testnet-and-compatible-developer-tooling/55156/4)
> (`rpc.test-zsa.org`, since August 2026; reset on 10 September 2026, then
> started again on 25 September as a new network with a corrected Orchard
> circuit) and on local regtest. The community ZSA testnet at `zsa.methyl.cc`
> is a separate network that Cachet does not target. Cachet is therefore **production-grade engineering around a
> testnet-grade product**, built so the tooling exists if the protocol
> ships. No mainnet claims are made.
>
> A note on names: QEDIT's forks call the upgrade that activates
> OrchardZSA on their chain `Nu7` (`BranchId::Nu7`,
> `zcash_unstable="nu7"`), so the code does too. That is not mainnet
> NU7 (ZIP 259), which activated in November 2026 without ZSA.

## What it does

- **Mint** — name, supply, long description, image. Cachet builds a real v6
  OrchardZSA transaction (zero-knowledge proofs included) and commits it to
  the chain. Reissue until you **finalize**; then the supply is permanent.
  Batch minting (`POST /api/v1/assets/batch`) puts up to 16 assets in ONE
  issuance bundle — one transaction, one signature, all-or-nothing.
- **Seal** — the metadata bundle is stored content-addressed, and its SHA-256
  travels inside the asset description, whose hash participates in the asset
  id (ZIP 227; the chain carries only that hash). Nobody — including the
  registry operator — can swap the name or image afterwards. An issuer can
  also seal an open supply later without minting a single unit
  (`/mint?seal=<asset id>`): an issue action with no notes and the finalize
  flag.
- **Verify** — every asset page re-fetches the bundle, re-hashes it with
  SubtleCrypto and compares against the on-chain commitment, client-side.
  Trust the math, not the registry.
- **Audit** — public per-asset history (mints, burns, finalization) with
  txids, and a supply ledger. Transfers are shielded and never appear: the
  registry shows exactly what the chain shows, nothing more. `/tx/<txid>`
  (`GET /api/v1/transactions/{txid}`) decodes any transaction's public parts:
  what it issues, burns or seals, and how many shielded actions it carries.
- **Identify** — every asset page derives, in the browser, the asset id
  (the 32-byte encoding of ZIP 227's Asset Base), the 64-byte Asset UUID
  and the description hash from the issuer key and the description, and
  shares the asset by link or QR code. Names are not unique: anyone can
  seal any name, so every name is shown with its issuer's key. Test
  vectors for other wallets and explorers live in
  [packages/registry-spec/vectors](packages/registry-spec/vectors/zip227-identity.json).
- **Discover** — the registry lists every asset on the chain, as a list or a
  gallery of sealed images, ordered by attested names, recent activity
  (issuance, burn or seal; never transfers) or chain order. Issuer pages
  group what one issuance key minted.
- **Hold** — a wallet panel tracks the server accounts' spendable balances
  through trial decryption, incremental and cached.
- **Mint in your browser** — `/mint` generates a seed that never leaves the
  page, derives your own issuer identity, builds the transaction and its
  zero-knowledge proof in a Web Worker (the ZSA stack compiled to WASM),
  and hands the server nothing but signed bytes to relay. Works on the
  public read-only instance precisely because the instance signs nothing.
  Proving is threaded and the proving key is cached per session (a
  30-line vendored patch to zcash_primitives, see
  [server/vendor/librustzcash](server/vendor/librustzcash/README.md)):
  on cross-origin-isolated pages the worker proves over up to 8 wasm threads
  and warms the key while the user fills the form — a mint proves and
  signs in a measured 5.6 s, vs 43.4 s for the original single-core
  pipeline (7.7x). Falls back silently to single-core anywhere else.
- **Swap** — two browsers trade two assets in ONE OrchardZSA transaction:
  both sides land together or not at all, and nobody holds anything in
  between. The maker parks the offered units in a one-off swap slot of its
  seed and publishes an offer; the taker builds, proves and signs the whole
  swap; the maker's page checks it pays what was asked and countersigns its
  own spend. The public board at `/swaps` carries the three messages and
  holds no key: it checks a take's proof before holding an offer for it, and
  lists offers only while they stand on a recent Orchard root of the chain.
  Protocol, limits and alternatives in
  [docs/adr/004](docs/adr/004-atomic-swaps.md).
- **Transfer & burn in your browser** — the same page scans the chain
  _locally_: raw blocks are public data identical for every caller
  (`GET /api/v1/chain/transactions`), and trial decryption, nullifier
  tracking and Merkle witnesses happen in the wasm module — the server
  never learns which notes are yours. Spend what you hold (transfer to
  any unified address, or burn), proof built in the page, relay only
  sees signed bytes.
- **Mirror it** — `GET /api/v1/snapshot` exports the whole registry as a
  deterministic payload sealed under the operator's Ed25519 key
  (`cachet-server --generate-snapshot-key`); any mirror can serve the
  file, any client can verify it — `python scripts/mirror.py` pulls the
  snapshot, checks its signature against the operator key you pin, and
  re-hashes every referenced bundle locally; the asset pages check each
  description against its asset id. Format + verification procedure in
  [packages/registry-spec](packages/registry-spec/README.md).
- **Moderate honestly** — an operator denylist (`cachet-server moderate`
  over SSH, or the token-gated `/admin` page when `CACHET_ADMIN_TOKEN`
  is set) can withhold a bundle, a description or a whole issuer
  (HTTP 410 `hidden-by-operator`, reason + timestamp, reversible), or
  purge a bundle's bytes outright for content it must not keep, but can
  never alter one: metadata is content-addressed and verified
  client-side. A registry can withhold, it can never lie.
- **Resolve** — the chain stores only description _hashes_; anyone can teach
  the registry an asset's plaintext description, and it is accepted only if
  it hashes to the on-chain commitment (ZIP 227). Permissionless and
  unforgeable — the registry cannot be lied to. Every name is labeled by
  its provenance: sealed into the asset id, or an issuer's unverified
  free-text label.
- **Publish** — `CACHET_READ_ONLY=1` turns an instance into a public,
  browse-and-verify deployment with every wallet-signing mutation
  disabled (HTTP 403). Description resolution (verification, not
  issuance) and metadata upload stay open: community mints seal full
  bundles — name, description, image — and a chain-anchored garbage
  collector sweeps any bundle that no resolved asset description
  references, so durable storage always costs a real zero-knowledge
  proof.

Works against a local OrchardZSA **regtest** (Docker) or the public **ZSA
testnet** (`CACHET_NETWORK=zsa-testnet`). Either chain can be reset by its
operators: the registry detects it, drops its index and re-indexes from the
start on its own; what was issued before exists only on the abandoned
chain, while sealed bundles stay served for a re-mint under the same key.

## Scope and non-goals

Cachet is **neutral issuance and verification infrastructure** for every
kind of ZSA — fungible tokens, tickets, editions, one-of-ones. It is
deliberately not a marketplace: the swap board is a mailbox between two
browsers, with no order matching, no fee, no custody and no escrow. Some
lines are structural:

- **No custody, ever.** Cachet never holds a user's assets or funds, has no
  hosted-wallet phase and no escrow phase. The server wallet spends only
  the operator's own testnet notes.
- **No ownership database.** Holders, balances and transfers are shielded;
  Cachet does not track, mirror or attest who owns what — so there is no
  assignment registry to anchor, snapshot or lose.
- **No allowlists, no accounts, no social quests.** Reading, verifying and
  issuing all require nothing: anyone can mint from the browser on the
  public instance, under their own key. Only the operator's own wallet
  needs an instance of its own.
- **Derived data, plus the bundles themselves.** Postgres holds
  chain-derived state and the content-addressed bundles the chain commits
  to by hash. Integrity never depends on it — bundles are hash-verified
  client-side — only availability does (ADR-001, PRIVACY.md P4).

## Architecture

```
console/                 Next.js console: landing, mint studio, registry, asset pages, swaps
server/crates/domain     Pure business types — no chain, no I/O
server/crates/notes      Shared Orchard note tracking (server wallet + browser wallet)
server/crates/chain      Node RPC, indexer and server wallet on the QEDIT protocol forks
server/crates/index      Postgres: the chain-derived cache, plus what the chain cannot rebuild
server/crates/api        axum HTTP API, OpenAPI generated from code
server/crates/swap       Atomic two-party swaps in one OrchardZSA bundle (pure logic, also in the wasm)
server/crates/mint-engine  The browser engine: the ZSA stack compiled to WASM
server/crates/verify-engine  Asset-id derivation alone (no circuit): 250 KB wasm, loaded per asset page
packages/api-client      TypeScript client generated from the OpenAPI document
packages/registry-spec   The metadata format: description envelope + content-addressed bundle, ZIP 227 vectors
scripts/mirror.py        Mirror any registry, re-hashing every byte (no dependencies)
scripts/restore.py       Rebuild an instance's content from a mirror, over its public API
scripts/verify-site.py   Check that a live site serves the engine bytes this repo commits
server/vendor            Patched orchard and zcash_primitives, each change listed in its README
infra/                   docker-compose (regtest + Postgres), wasm engine build, prod deploy
docs/whitepaper          The working paper (generated PDF, measured claims only)
```

Two rules carry the design (see [docs/adr/001](docs/adr/001-architecture.md)):

1. **The protocol boundary.** The alpha QEDIT forks (orchard/librustzcash
   with ZSA support, vendored or pinned by exact rev) are imported only by
   the protocol crates: `chain`, `notes`, `swap` and the two wasm engines.
   `domain` and `index` never see them, and the API's own code reaches them
   only through `chain` and `swap`. When upstream breaks, those crates
   change; the domain, the API contract and the console do not.
2. **One source of truth per direction.** The chain is the source of truth
   for state — Postgres holds reconstructible derivations, plus the three
   tables it cannot rebuild (the description journal, the content-addressed
   bundles, and operator moderation). The Rust types are the source of truth
   for the API (OpenAPI and the TS client are generated, never hand-written).

## Quickstart

Prerequisites: Rust ≥ 1.86, Node 22 + pnpm, Docker.

```bash
# 1. Start the OrchardZSA regtest + Postgres (image build: see docs/SETUP.md)
docker compose -f infra/docker-compose.yml up -d

# 2. Run the server
cargo run --manifest-path server/Cargo.toml --bin cachet-server
# → API on http://localhost:8080, interactive docs at /api/docs

# 3. Run the console
pnpm install && pnpm dev
# → http://localhost:3000
```

To run against the public ZSA testnet instead, generate a private seed with
`cachet-server --generate-seed` and set `CACHET_NETWORK=zsa-testnet`,
`CACHET_SEED_PHRASE`, and `CACHET_SCAN_START_HEIGHT` — full walkthrough in
[docs/SETUP.md](docs/SETUP.md).

## Development

```bash
# Rust: format, lint (warnings are errors), test
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test

# Web: typecheck, lint, build
pnpm typecheck && pnpm lint && pnpm build

# Regenerate the TS client after changing the API
pnpm openapi:export && pnpm openapi:generate

# End-to-end: the full UI lifecycle against a real regtest chain
pnpm --filter @cachet/console e2e
```

CI runs all of the above on every push and pull request — including the
Playwright suite against a real OrchardZSA regtest node built from the
pinned QEDIT Zebra commit. See [CONTRIBUTING.md](CONTRIBUTING.md) before
opening a PR.

## Privacy

This project serves the Zcash community; privacy is a requirement, not a
feature. The console and server ship with **no telemetry, no analytics, no IP
logging**, strict CORS, `no-referrer` on outbound links, and no third-party
requests at runtime — the verifiable rules live in
[docs/PRIVACY.md](docs/PRIVACY.md).

## Security

This is alpha software built on alpha protocol dependencies. Do not use it
with value-bearing keys. To report a vulnerability, see
[SECURITY.md](SECURITY.md).

## Support

Cachet is free infrastructure for the Zcash ecosystem. If it is useful to
you, donations keep it running — shielded, of course. The
[support page](https://cachetzec.com/support) says the rest. Mainnet ZEC,
unlike everything else here:

```
u1rkcc55ajpuvwxlml7rnk9lx9gu54hzzyzr356n7czrtral9p2zdcw5sm3htj9pvrl2mzx036qkejt7pkjk90kvedk6x9nghdqxv892w4wqdtxmagxsj8pynu9pr9al540dx4jg9saekeea5dmafaa09fqvcdgptxffre68uxdsu674u8
```

## License

[MIT](LICENSE). Started by [0xPierre](https://x.com/0xPierre_com) and meant
to outgrow him: fork it, self-host it, take it further.

Bundled fonts (Bodoni Moda, DM Mono — used to render the OpenGraph
images) are under the [SIL Open Font License](console/src/app/og-fonts/OFL.txt).

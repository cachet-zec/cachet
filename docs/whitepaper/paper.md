---
version: 1.7
describes: the live instance
date: 1 December 2026
live_at: cachetzec.com
chain: Public ZSA testnet
license: MIT
contact: cachet_zec@proton.me
kicker: Issuance console · verifiable registry
subtitle: An open registry, browser mint studio
subtitle2: and swap board for Zcash Shielded Assets
lede: "A working paper: every claim in this document is measured,"
lede2: running at a public URL, or cited. Nothing is announced.
footer_cover: Testnet · no mainnet claims
---

@kicker Abstract

# What this is, and what it is not

Zcash Shielded Assets (ZSA) give Zcash native multi-asset support with a property no other production chain offers: issuance and supply are public and auditable, while holders, balances and transfers are cryptographically hidden. The protocol is specified (ZIPs 226 and 227), independently audited, and live on a dedicated public test network. What it lacked was tooling: at the time of writing there was no graphical way to issue an asset, no registry to browse what exists, and no way for a person to verify an asset's metadata without writing code.

Cachet fills that gap with four pieces, all running today at cachetzec.com: an issuance console, a verifiable registry that indexes every asset on the chain regardless of who issued it, a browser mint studio in which seeds are generated, transactions are built, zero-knowledge proofs are computed and signatures are made entirely inside the visitor's browser, with the server reduced to a relay that can refuse but never alter, and atomic swaps: two browsers trade two assets in one shielded transaction, through a public board that carries their messages and holds no key.

This is a working paper, not a whitepaper in the promissory sense. Sections describe software that runs, with measurements taken on it, and the source is licensed under the MIT license. Where something does not exist yet, the text says so plainly. Version 1.7 corrects what version 1.6 said about mainnet, about ZIP 227's display rule and about ZIP 227's names, and describes the deployment of 1 December 2026.

> A browser-minted proof of the whole pipeline, checkable today: asset 0917f84a…716907 ("Cachet Genesis Print") was created from the live page. When the testnet started again as a new network on 25 September, it was minted again from the content this registry kept, under the same id, and confirmed at height 383 of the current chain; its page re-derives the id and re-hashes the bundle in front of you. The first such proof, 3081f54e…cdb70e (30 August 2026, height 520), went with the chain its operators reset on 10 September; its derivation is still pinned as the engine's test vector. The registry kept what such assets sealed (GET /api/v1/kept), and the mint page brings one back under the same id, refusing a seed that derives another.

## What already runs

@cols 46,24,30
@monocol 3

| Component                                                                                    | State                               | Where to check                       |
| -------------------------------------------------------------------------------------------- | ----------------------------------- | ------------------------------------ |
| Issuance console (mint, batch mint, transfer, burn)                                          | Running                             | cachetzec.com/console                |
| Registry: every asset on the chain, exact supplies                                           | Running, 4,303 assets on 1 December | cachetzec.com                        |
| In-browser verification: asset id re-derived first, bundle re-hashed after                   | Running                             | any asset page                       |
| Issuer key beside every name; names several assets share, flagged                            | Running                             | registry, swaps page                 |
| Per-asset public history; transfers never shown                                              | Running                             | any asset page                       |
| ZIP 227 identity re-derived in the browser: asset id, Asset UUID, QR; published test vectors | Running                             | any asset page                       |
| Transaction decoder: the public parts of any transaction                                     | Running                             | cachetzec.com/tx/<txid>              |
| Issuer collections (assets grouped by issuance key)                                          | Running                             | cachetzec.com/issuers                |
| Permissionless, hash-verified description resolution                                         | Running                             | POST /api/v1/assets/{id}/description |
| Operator moderation (availability-only denylist)                                             | Running                             | 410 hidden-by-operator               |
| Browser mint studio (keys never leave the page; threaded, key-cached proving, 7.7x)          | Running                             | cachetzec.com/mint                   |
| Browser transfers and burns (notes scanned locally, never revealed)                          | Running                             | same page                            |
| Sealing an open supply without minting a unit                                                | Running                             | /mint?seal=<asset id>                |
| Atomic swaps between two browsers, one OrchardZSA transaction                                | Running                             | cachetzec.com/swaps                  |
| Public swap board: messages only, takes verified, offers held to recent roots                | Running                             | GET /api/v1/swaps                    |
| Community mints with sealed descriptions and images (chain-anchored storage GC)              | Running                             | cachetzec.com/mint                   |
| Signed registry snapshots (deterministic, Ed25519, mirrorable)                               | Running                             | GET /api/v1/snapshot                 |
| Signed-tx relay (mint relay, refuses or mines, never alters)                                 | Running                             | POST /api/v1/relay                   |
| Read-only public deployment, throwaway seed only                                             | Running                             | this instance                        |

@kicker 1 · The gap

# A finished protocol with no front door

The ZSA protocol reached an unusual state in 2026: complete and idle. ZIP 227 specifies issuance, ZIP 226 specifies shielded transfer and burn, Least Authority audited the OrchardZSA implementation in January 2025, and since 2 August 2026 a dedicated public test network operated by QEDIT has enforced the rules from its genesis block (it was restarted from block zero on 10 September 2026, then started again on 25 September as a new network with a corrected Orchard circuit).

Mainnet is another matter, and the year moved it in a direction worth stating precisely. NU6.3 (Ironwood, July 2026) gave mainnet a version 6 transaction format, ZIP 229, which carries no ZSA bundles, and sealed the Orchard pool: funds can only leave it. NU7 (ZIP 259) activated in November 2026 without ZSA. ZIPs 226 and 227 name no network upgrade. The ZSA-carrying v6 format Cachet builds is the one the withdrawn ZIP 230 specified, and it lives only on QEDIT's test network and on local regtest. Since OrchardZSA extends Orchard, a mainnet ZSA first has to be carried over to the Ironwood pool, or a successor, in a transaction format that can hold it: a governance and engineering timeline nobody controls, and no date exists.

Meanwhile the only way to issue an asset was a developer command-line workflow against pinned alpha forks of the core Rust libraries: clone the right revisions, set an unstable compiler flag, derive keys by hand, build and mine your own block. Wallet teams had nothing to test against; curious users had nothing to look at; the protocol's strongest argument, that it works, was invisible.

Cachet's bet is that the period before activation is exactly when the tooling should be built and hardened in public: on a public test network, mistakes are free, and when the protocol ships, the ecosystem starts with a registry, a mint studio and a browser signing stack instead of starting from zero. We call the posture "production-grade engineering around a testnet-grade product".

> A note on names. QEDIT's forks call the upgrade that activates OrchardZSA on their chain Nu7 (BranchId::Nu7, the zcash_unstable="nu7" compiler flag), so Cachet's code does too. That is not mainnet NU7.

## The asset model, in one paragraph

An OrchardZSA asset's identity is derived, never assigned: the asset id is a function of the issuer's issuance validating key and the BLAKE2b-256 hash of an issuer-chosen description string (only the hash is on chain; ZIP 227 sets no upper length, Cachet caps it at 512 bytes). Issuance is a public event: issuer key, amounts, recipients and a finalize flag are visible to anyone. Once an asset is finalized, consensus refuses further units forever, from anyone, including the issuer. After issuance, notes move inside the Orchard shielded pool: holders, balances, amounts and counterparties are hidden, and an asset transfer is indistinguishable from any other shielded transaction. Public existence, private ownership. Everything Cachet does is an interpretation layer over exactly these facts.

@kicker 2 · Principles

# Rules the software can be held to

Four rules carry every design decision. They are phrased so that violations are observable, and the deployment sections show how each is enforced structurally rather than by promise.

@cols 24,40,36

| Rule                                 | Meaning                                                                                                                                                                                  | Enforced by                                                                                                               |
| ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| The chain is the source of truth     | Every fact served is recomputable from public chain data; the database holds reconstructible derivations, plus the description journal and the bundles the chain commits to only by hash | deterministic indexer; drop-and-resync is routine (the index refolds from the chain)                                      |
| The registry can withhold, never lie | Metadata is content-addressed and its hash participates in the asset id; a registry can decline to serve bytes, it cannot substitute them                                                | clients re-derive and re-hash in the browser; moderation is availability-only (section 5)                                 |
| No custody, ever                     | No accounts, no hosted wallets, no escrow phase, no ownership database; the public instance holds a throwaway seed and signs nothing                                                     | read-only mode; browser-side signing (section 6); wallet endpoint disabled in public deployments                          |
| Privacy is opposable                 | No telemetry, no analytics, no IP logging, strict CORS, no-referrer on outbound links, no third-party requests at runtime                                                                | docs/PRIVACY.md rules P1-P8; rate-limiting keys live in memory only; the proxy strips client addresses from its error log |

A fifth, softer principle governs the text you are reading: measured claims only. Numbers in this paper come from benchmarks run on the shipped binaries and pages, or from the live deployment on the date given, and the paper prefers "we measured X on Y hardware" to "up to X".

@kicker 3 · The registry

# Indexing everyone, trusting no one

The indexer scans every block from height 1 and folds every issuance bundle and burn it finds, whoever the issuer is. For each asset it maintains: the asset id, the on-chain description hash, the issuer's issuance validating key (ZIP 227 canonical encoding), the exact supply (issued minus burned, computed, never sampled), the finalization state, and the public event history with heights and transaction ids. Transfers never appear anywhere, because they do not exist in public chain data; the interface says so explicitly on every asset page rather than leaving an ambiguous blank.

## Sealed metadata: the v1 envelope

Assets minted through Cachet commit their metadata cryptographically. The display name and the SHA-256 of a content-addressed metadata bundle (long description, optional image) travel inside the asset description, whose hash the asset id commits to:

```
{"v":1,"name":"Zcon Ticket 2027","sha256":"<hex of the bundle bytes>"}
```

Because the description hash participates in the asset id, the bundle is bound to the asset forever: nobody, including the registry operator, can swap the name or image afterwards. An asset page checks both links locally, identity first. An asset id is derived, not assigned, so the page recomputes it from the issuance validating key and the description it was served. A registry can serve any description it likes; it cannot serve one that derives the right id. Only once the id matches does the page show a name, an image or any sealed text; a registry that serves no usable issuer key gets "cannot be checked", never a check left pending, and a description that derives another id gets the id and a red warning, nothing it carries. Then the bundle, re-hashed with SubtleCrypto against the commitment inside that verified description. Integrity therefore never depends on trusting the server. A separate creator signature is deliberately absent: the issuance bundle's own ZIP 227 signature already covers the description hash, and therefore, transitively, every byte of the metadata. A second signature only adds value for mutable metadata, which this format refuses to support.

## Identity anyone can recompute

ZIP 227 derives everything from two public inputs, the issuer key and the description. Its Asset Identifier is the pair of the issuer key and the description hash (BLAKE2b-256, personalized "ZSA-AssetDescCRH"); its Asset UUID is a 64-byte BLAKE2b-512 of that pair ("ZSA-Asset-Digest" is the personalization, and earlier drafts called the value the Asset Digest); its Asset Base is the UUID hashed to the Pallas curve, and the 32-byte encoding of that point is what the chain, Cachet's API and its URLs call the asset id. An asset page derives the description hash, the UUID and the id in the reader's browser, with a 250 KB verification engine that carries no circuit, and shows the UUID and the description hash only once the id it derived matches the one requested; none of them is taken from the registry. The UUID is the compact form ZIP 227 suggests wallets exchange, and the page offers it, like the page itself, as a link and a QR code. Test vectors for all three, computed with the stack the testnet verifies with and cross-checked against Python's hashlib, are published in the registry specification for other wallets and explorers.

## Reading any transaction

A transaction id is often all a person is given. GET /api/v1/transactions/{txid} and its page decode what the chain makes public in any transaction: the assets it issues and in what amounts, whether it seals a supply, what it burns, and how many shielded actions it carries. The recipients of issued notes are public on chain too; the page leaves them out on purpose, since showing them would only make an address easier to link to a person. Each asset page also keeps a supply ledger, issuance by issuance, linked to the decoded transactions.

## Permissionless resolution, and names that are not identities

The chain stores only hashes, so the plaintext description of a foreign asset is unknown until someone provides it. Anyone can: the resolution endpoint accepts a candidate description and records it only if its personalized BLAKE2b-256 matches the on-chain commitment. No account, no signature, no trust; a matching preimage is definitionally correct, and the registry cannot be lied to. The endpoint stays open on read-only deployments because resolution is verification, not issuance.

Every displayed name carries its provenance so the interface can render trust states honestly: envelope names are sealed into the asset id, free_text labels are issuer-chosen and unverified (shown dimmed and italic), and unresolved assets are identified by their id alone. Provenance is not identity, though. A sealed name is bound to its asset id, not to an issuer, and anyone can seal any name: ZIP 227 accordingly tells wallets not to display a description alone as an asset's name. So every name Cachet shows comes with a short fingerprint of its issuer's key, the swaps page flags a name several listed assets carry, and posting or taking an offer on such an asset first shows its full id and issuer key. Names are also cleaned of control, bidirectional and zero-width characters before they are shown, in the API and in the console alike.

## Mirrors: signed snapshots

Because everything the registry serves is derived and verifiable, the registry itself can be mirrored. GET /api/v1/snapshot exports every known asset as a deterministic payload (sorted, no timestamps: the same chain state always produces byte-identical bytes) sealed under the operator's Ed25519 key with a detached signature. A mirror serves the file as-is; a client verifies it from the wire fields alone, in two steps (hash the payload, verify the signature over the domain-separated hash), documented in the registry specification. The one thing a verifier must anchor out of band is the operator's public key, which is printed here for exactly that reason. The cachetzec.com instance signs with:

```
675252079a5bed76ccc48fb65c7dddb0cf7d072e4fed609fcafcf40be4e0e13f
```

> A snapshot signed by any other key is not this registry, whatever the mirror claims. The same key is shown in the site footer, in the instance's /api/v1/chain response, and built into scripts/mirror.py, which refuses a snapshot signed by any other; this paper is the durable anchor. The snapshot vouches for the descriptions under that key; checking each description against its asset id is the asset page's job, or the verification engine's.

## What an independent registry is for

Provenance on this testnet is its own worked example. On 1 December 2026 the current chain carries 4,303 assets under 17 issuance keys; one key holds 4,283 of them, and 4,290 of the 4,303 have no known description: automated batches. Everything issued under a key that several efforts may share is attributable to no one in particular, whatever any announcement says about it. Cachet does not editorialise about that. It shows the issuance key on every asset, groups assets by it, and lets the reader see for themselves which assets share an identity and which stand alone. Assets minted through the browser studio each carry a key derived in their own minter's page, and the interface makes that difference visible rather than asking anyone to take it on trust.

@kicker 4 · Provenance

# Issuers and collections

The chain makes exactly one provenance statement: these assets were minted under the same issuance key. Cachet exposes it as first-class data. Every asset response carries its issuer's validating key; a collections view groups the chain by issuer with asset counts, finalized counts and circulating supplies; every asset page links to the issuer's full list; and every name in the interface carries the key's fingerprint. What the key does not say, the interface also states: nothing about who the issuer is in the real world. Real-world identity is an attestation problem that no chain can solve, and Cachet does not pretend to solve it either.

Because issuance is the only transparent moment in an asset's life, initial mint recipients appear in public issue notes. Cachet's own server wallet mints to itself (account 0) and distributes by shielded transfer afterwards, so the public record binds assets to the issuer, never to a customer address. Browser-minted assets behave the same way: the issue note pays an address of the minter's own account, derived in the page. Since 0.5.0, for both, that is a dedicated diversified address, not the one the wallet hands out to be paid: addresses of one key cannot be linked without its viewing key, so the public issue note never exposes an address a person shares.

@kicker 5 · Moderation

# Availability, not truth

A public registry distributes bytes, so its operator carries responsibility for what it serves, and needs a lever that does not compromise the integrity story. The lever is an operator denylist with one rule: a registry can withhold, it can never lie.

```
cachet-server moderate list | hide-bundle <sha256> [reason] | unhide-bundle
  | hide-description <asset_id> [reason] | unhide-description
  | hide-issuer <issuance_key> [reason] | unhide-issuer
```

Hiding a bundle makes its endpoints answer 410 Gone with the problem type hidden-by-operator and an explicit interface state, distinct from "unavailable", because an act of moderation should be visible as one. Hiding a description renders the asset unresolved. Every entry records a reason and a timestamp and is reversible; nothing on chain changes, the asset and its supply remain listed, and any other registry can keep serving the identical self-verifying content. Moderation is exercised at the server over SSH, or through an optional token-gated admin surface that does not exist unless the operator configures it, and either way it can only withhold, never alter.

On the public instance the abuse surface is narrow by construction anyway. A bundle that no resolved asset description references is swept by a garbage collector after a grace window, so durable storage costs a real zero-knowledge proof and leaves a public, attributable trace: the store grows only with what the chain committed to. Everything a client can make the instance hold or compute is bounded. Request bodies are sized to each write path (256 KiB for a relay, 320 KiB for a metadata upload); uploads are budgeted per client in count and in bytes, under a salted, non-invertible key that dies with the process (P2); sealed images are bounded in size and must carry the file signature of their declared format; the orphan pool is capped from the first upload after a restart; the in-memory cache of raw blocks has a byte budget; proof checks for swap takes run under a global budget. The instance pauses its own write paths under a relay flood and reopens on its own, one address landing at most a quarter of the threshold that trips it, and the operator can pause them outright or purge a bundle's bytes it must not keep.

@kicker 6 · Browser-side issuance

# Your keys never leave the page

The centerpiece. Hosted issuance has a structural flaw on ZSA: whoever holds the issuance key owns the identity of every asset minted with it, so a service that signs for its users collapses all of them into one issuer and can impersonate any of them later. The only honest design is to move signing into the user's hands, and the browser is where users already are.

Cachet compiles the ZSA protocol stack itself (the QEDIT forks of orchard and librustzcash, with halo2 and the BIP-340 secp256k1 implementation) to WebAssembly, producing an engine of about 4.5 MB that runs in a Web Worker. Two builds of it ship: a single-core one that runs anywhere, and a threaded one (rayon over shared-memory wasm threads) the worker prefers on cross-origin-isolated pages; section 8 has the measurements. In the page: BIP-39 seed generation, ZIP-32 issuance and spending key derivation, v6 transaction construction, the Halo2 proof for the mandatory Orchard action, and the BIP-340 issuance signature. The seed lives in page memory only and is forgotten on reload; the page says exactly that next to a checkbox the user must tick. The server receives one thing: the finished, signed transaction bytes.

Notably, no forks were required to reach wasm32: the single-core build routes halo2 through its rayon-free fallback, the threaded build re-enables the same "multicore" path native binaries use (over shared-memory wasm threads), and clang builds the secp256k1 C sources for the wasm target. Both variants are built by one script in the repository, the threaded one with a dated nightly toolchain so that a rebuild gives the same bytes, and the served files can be checked against the hashes the repository commits (scripts/verify-site.py).

## The relay: a server that cannot cheat

POST /api/v1/relay accepts the signed bytes, checks that the transaction carries an issuance or Orchard bundle (this is a ZSA relay, not a general broadcast service), assembles a block from the node's template and submits it, since block production on this testnet is client-driven. The relay can refuse; it cannot alter what was signed, spend anything, reissue anything, or mint under the user's identity, because it never sees a key. For the same reason the endpoint is open on the read-only public instance: read-only means "this instance signs nothing", and a relayed transaction was signed by the sender's own browser-held key. After relaying, the page teaches the registry its own description through the resolution endpoint of section 3, so the new asset appears with its verified name immediately.

## Sealing a supply without minting

An issuer who left a supply open can close it later without minting a single unit. ZIP 227 allows an issue action with no notes provided it carries the finalize flag (consensus refuses only an action that is both empty and open), so the page builds exactly that from the issuer's own seed, after checking that the seed derives the asset's id from the description this registry holds. The seal is public from that block on, and consensus refuses further units forever.

## The browser wallet: spending without being seen

Issuance is only half a life cycle, so the page also transfers and burns. The hard part is not the proof, it is the lookup: spending a note requires knowing which notes you own and a Merkle path for each, and asking a server for either would tell it exactly which notes are yours. Cachet refuses that trade. The registry serves raw blocks (GET /api/v1/chain/transactions): public data, byte-identical for every caller, so requesting it reveals nothing. The wasm module ingests those blocks and does what the server's own wallet does, locally: trial-decrypts every Orchard output against the seed's viewing key, reads plaintext issuance notes, tracks nullifiers, and maintains the note commitment tree so it can witness its own notes. Holdings, recipients and amounts exist only in page memory; the server sees one thing, the final signed bytes, exactly as it does for a mint. Transfers go to any unified address, burns destroy supply on chain, and the whole cycle (mint, scan, self-transfer, burn) runs in the end-to-end suite on every change.

@kicker 6 · Browser-side issuance, continued

# Measured, end to end

@cols 70,30

| Operation (in-browser wasm)                                                | Measured                                      |
| -------------------------------------------------------------------------- | --------------------------------------------- |
| Engine fetch and compile (4.0 MB module, 0.5.0)                            | 24 ms warm cache · ~0.5 s cold                |
| ZIP 227 descriptor hash                                                    | 6.4 ms                                        |
| Issuer identity derivation (ZIP-32 + BIP-340 + Pallas)                     | 7.2 ms                                        |
| Halo2 proving key construction (single-threaded, per session)              | 17.3 s                                        |
| Proof for a 2-action OrchardZSA bundle (single-threaded)                   | 26.1 s                                        |
| Proving key + proof + signature, threaded build (8 wasm threads)           | 13.2 s (3.3x)                                 |
| Proving key alone, threaded (cached per session, warmed during form entry) | 7.9 s                                         |
| Proof + signature with the key already cached                              | 5.6 s (7.7x)                                  |
| Complete mint from the live page (prove, sign, relay, mine)                | about 30 s threaded · under 2 min single-core |

> Measured on Cachet 0.5.0, before the corrected circuit; not measured again since. Bench environment: desktop-class consumer CPU, Chromium-based browser, the engine as deployed at cachetzec.com. The end-to-end line is the production mint of "Minted From A Browser", confirmed at testnet height 520 under issuer key 00de18a2…ae78, on the chain as it stood before its reset. A second live mint from the threaded build ("Eight Threads", asset 692d5ac5…, same day, same chain) completed in about half a minute, resolution included.

@kicker 7 · Swaps

# Two assets, one transaction

Shielded assets are only half useful if trading them needs a custodian. OrchardZSA already has what a custodian would provide: one bundle carries actions of several assets, and its binding signature balances each asset separately. So a single bundle can move asset A from a maker to a taker and asset B back. Both payments land in one transaction or neither does, and nobody holds anything in between: no escrow, no third party, no window in which one side has paid and the other has not.

Three messages make the swap. The maker first moves the units it offers into a one-off swap slot, a separate ZIP-32 account of its own seed, so that the offer exposes that slot's viewing key and one note, never the maker's main holdings. The offer carries the note, its Merkle path and the root it leads to, what the maker wants in return, and a fresh address to be paid at. The taker builds the whole bundle on that root: its own spends, the maker's spend, outputs paying both sides. It proves it and signs its own spends. The maker's page then reads the transaction it is asked to complete: it must spend exactly the offered note under the expected key, with no other action under that key, burn nothing, expire within 44 blocks of the tip the maker sees, and pay at least what was asked to the maker's address, which the page checks by decrypting the outputs with its own key. Only then does it sign its single spend, and the taker relays the transaction. Neither page announces the swap until the chain shows it in a block.

What makes this possible is that the signature hash commits to a transaction's effects (ZIP 244: with no transparent input it is the transaction id digest), so a maker can sign a transaction somebody else built, and sign nothing else. One small patch to orchard exposes the randomizer of a spend the taker built, so the maker can sign it with its own key; the patched copy is vendored with the change listed. QEDIT's partially created transaction format was not an option at this revision: it carries ZEC only.

## A board that holds messages, never keys

The three messages can be passed by hand, or through the registry's public board. Offers are public. A take is read back only by the maker and a countersignature only by the taker, each with a capability token its author was handed and of which the registry keeps only the SHA-256. The board signs nothing and could not move funds if it tried: a take is useless without the maker's signature, and the maker checks the transaction against its own offer before signing.

The board defends its own usefulness. Before a take holds an offer, the registry checks it without any key, cheapest checks first: at most 32 actions, the bundle spending the offered note on the offer's root, the taker's spends signed, the binding signature balancing every asset, and last the proof. Blocking an offer therefore costs a real proof over real notes. A take holds an offer for two minutes; the maker's page, which answers takes by itself, releases one it refuses at once, and an offer stays listed only while that page checks in. Roots age too: a wallet keeps checkpoints for its last 100 blocks and can build on no older root, so the registry reads each block's final Orchard root from the node, accepts an offer only on a recent one, lists it while a taker still has ten blocks to scan and prove in, and then reports it stale; the maker's open page posts the same units again on the current root.

Each side learns what the swap needs and no more. The taker sees the offered note, by design the only thing its slot holds, and the address the maker is paid at; the maker sees a transaction whose foreign spends are nullifiers and whose foreign outputs are encrypted to the taker. The operator learns which assets trade in what amounts, as anyone reading the board does, and sees the transaction before it is relayed, as it sees any relayed transaction. Passing the messages by hand keeps them off the registry entirely.

> No swap has been timed on the public instance yet, so this section carries no timing. A swap is between two parties and one offered note, pays no fee, like every Cachet transaction on the testnet, and a maker cancels by withdrawing the slot. The data model, one amount of one asset given for one amount of another, is meant to map onto the swap orders that ZSA's next transaction version is expected to bring. Protocol and alternatives: ADR 004 in the repository.

@kicker 8 · Performance

# From one minute to seconds: a measured path

Proving cost is the number that decides whether browser issuance feels like a tool or a demo, and the page load around it matters just as much. This section separates what is deployed and measured from what waits on upstream. Its figures were measured on Cachet 0.5.0, on the circuit the testnet used before 25 September. The engine has since grown to about 4.5 MB, with the swap logic and the corrected circuit's stack, and its proving times have not been measured again.

## Deployed now

Two static passes cut the engine's wire cost by 74 percent: binaryen's wasm-opt shrinks the module from 6.03 MB to 4.04 MB, and zstd compression at the TLS proxy brings the actual transfer to 1.56 MB, about the weight of an ordinary hero image. The worker is spawned the moment the mint page mounts, so the engine downloads and compiles while the visitor reads the identity step, and it is cached for an hour with a stale-while-revalidate day, so returning visitors skip the download entirely. The result is that by the time a first-time visitor has generated and saved a seed, the engine is ready.

## Threads: deployed and measured

Proving is no longer single-threaded. A second engine build rebuilds the Rust standard library with shared-memory atomics and re-enables the multicore halo2 path over a rayon pool of web workers; the console serves the cross-origin isolation headers (COOP/COEP) that shared memory requires, and the mint worker picks the threaded build when the page is isolated, falling back to the single-core build silently anywhere else. Measured on the same consumer CPU with an 8-thread pool: the whole proving pipeline (proving key, proof, signature) drops from 43.4 s to 13.2 s, a 3.3x speedup. The remaining fixed cost was the proving key itself, which the upstream builder rebuilt on every transaction; a thirty-line vendored patch to zcash_primitives (documented in the repository, a candidate for an upstream pull request) memoizes it per process, and the mint studio warms it in the background the moment the user confirms their seed is saved, seconds the user spends typing the asset's name anyway. A mint with the key already cached proves and signs in 5.6 s on the same hardware: 7.7x over the single-core baseline, and the minute-scale mint becomes a ten-second one.

## Upstream: the Zakura question

In late August 2026 the Zakura team released Zakura Common, optimized forks of the Zcash cryptography stack reporting 5x faster desktop proving, 14x on mobile and 21x Sinsemilla hashing, consensus-identical and MIT/Apache licensed, already adopted by Zakura's node and by Tachyon. We investigated adopting it for the mint engine the day it was announced. The finding is clean: Zakura Common targets the current generation of the trait ecosystem (ff 0.14, group 0.14), while the entire ZSA stack lives one generation back (ff 0.13), because the QEDIT branches fork from that era. The two cannot be linked into one program. The unlock is a rebase of the ZSA branches onto the new stack, upstream work that the road to mainnet requires anyway; when it happens, Cachet's browser proving inherits the speedup by changing version pins. Stacked on the 7.7x already shipped and measured, one-second browser issuance stops being a slogan and becomes an arithmetic expectation, and we intend to verify it the same way we verified everything else here.

@kicker 9 · Deployment

# A public instance built to be worthless to attack

The public instance runs on a small privacy-hosted VPS as four containers behind a TLS proxy: the console, the server, Postgres on the internal network only, and Caddy. Images are built elsewhere and shipped; the box never compiles and never holds source. The server boots with CACHET_READ_ONLY=1 and a throwaway seed generated for this instance alone: the real issuer seed has never touched the machine. Server-side minting, transfers, burns and the wallet endpoint answer 403; the wallet endpoint in particular, because an operator's shielded balances are exactly the kind of information this project exists to keep private.

Rate limiting is per-client (30 requests per second sustained, burst 60, HTTP 429 beyond), keyed on addresses that exist in memory only and are pruned every minute, never logged. The proxy keeps no access log, and deletes the client's address, port and headers from the error lines it writes for a failed request. Security updates install unattended. Most of the database is dispensable by design: derived state refolds from the chain. Three tables are not chain-derivable: the description journal, the content-addressed bundles whose bytes the chain commits to only by hash, and the operator's own moderation list. They are dumped daily on the host, with two small operator tables, and a dump is kept only once every table is in it. Integrity never depends on that backup: a served bundle is verified against its on-chain hash in the reader's browser, so the store can be lost or replaced, never forged.

## What a full compromise yields

@cols 45,55

| An attacker who fully owns the public instance can…                                                                                            | …and cannot                                                                                                                                                               |
| ---------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Deface the website and serve wrong pages (until redeployed)                                                                                    | Forge metadata past verifying clients: the asset id is re-derived and the bundle re-hashed, both in the browser, before anything is shown                                 |
| Refuse to serve: bundles, names, the relay (availability loss)                                                                                 | Steal funds or assets: the throwaway seed holds nothing and signs nothing                                                                                                 |
| Read the same public chain data anyone can read                                                                                                | Learn holders, balances or transfers: the instance never has them                                                                                                         |
| Spend the instance's worthless testnet seed                                                                                                    | Mint as any real issuer: asset ids derive from keys it does not have                                                                                                      |
| Withhold or delay swap messages, or show a stale board                                                                                         | Make a swap pay less than offered, or move a maker's units: the maker's page checks the transaction against its own offer before it signs                                 |
| Serve malicious page code: seeds typed into a compromised page are at risk, the structural cost of every web wallet, stated rather than hidden | Hide the tampering for long: the console is open source, the engine is built by the same one script CI runs, and every served engine file can be diffed against a rebuild |

> The last row is the honest limit of "your keys never leave the page": the page itself must be authentic. Planned hardening: signed releases and a reproducible application bundle. The strongest mitigation ships today: run your own instance. A node will not take these transactions directly (the testnet has no miner and they pay no fee), so any instance's relay can stand in for this one; it is a convenience, not a chokepoint.

@kicker 10 · Limitations

# What this is not, on purpose or not yet

By design. Cachet is not a marketplace and will not become one; the swap board does not change that, since it matches no orders, takes no fee and holds neither funds nor keys: two browsers trade directly. It takes no custody at any phase, runs no accounts, no allowlists and no ownership database. It hosts the images and descriptions its minters seal, bounded by the chain-anchored sweep of section 5, and withholds them only through auditable, reversible moderation. It does not attest real-world issuer identity. It makes no mainnet claims: everything here runs on a test network whose assets carry no value, and anyone who tells you otherwise about any ZSA project today is lying to you.

Not yet. Threaded proving needs a cross-origin-isolated browser context; elsewhere the mint studio falls back to the single-core build and an honest half-minute wait. The transaction builder takes output values as ZEC amounts, so this build can spend at most 2,100,000,000,000,000 units of an asset per output, while a ZSA note can carry any 64-bit amount; the mint studio caps issuance there rather than mint what it could not move. The stack rides alpha protocol forks pinned by exact revision, and tracks them deliberately slowly.

## Roadmap, gated on events rather than dates

@cols 38,62

| Gate                                                                                | What ships when it opens                                                                                                                                              |
| ----------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Application work (no external gate)                                                 | richer media (a two-level envelope so verification stops costing an image download); spending past the builder's per-output cap                                       |
| ZSA branches rebase onto the current crypto stack                                   | Zakura Common speedups inherited by pin change; the seconds-scale browser mint measurement                                                                            |
| ZSA is carried over to the Ironwood pool (or a successor) and scheduled for mainnet | Cachet rebuilt against that stack and its transaction format, then re-reviewed: same registry design, same in-browser verification, same browser signing, real assets |

@kicker References

# Citations and pointers

@cols 24,76
@noheader

| ZIP 226                  | Transfer and Burn of Zcash Shielded Assets (Draft) · zips.z.cash/zip-0226                                                                      |
| ------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| ZIP 227                  | Issuance of Zcash Shielded Assets (Draft) · zips.z.cash/zip-0227                                                                               |
| ZIP 229                  | Version 6 Transaction Format, deployed with NU6.3 (Ironwood) · zips.z.cash/zip-0229                                                            |
| ZIP 259                  | Deployment of the NU7 Network Upgrade · zips.z.cash/zip-0259                                                                                   |
| ZIP 244                  | Transaction Identifier Non-Malleability · zips.z.cash/zip-0244                                                                                 |
| NU6.3                    | Network Upgrade 6.3 (Ironwood), July 2026 · z.cash/upgrade/nu6-3                                                                               |
| OrchardZSA audit         | Least Authority, security audit of the OrchardZSA implementation, final report January 2025                                                    |
| QEDIT reference stack    | github.com/QED-it: orchard, librustzcash, zebra (ZSA branches, zsa1 line); the public testnet node at rpc.test-zsa.org since 25 September 2026 |
| ADR 004                  | Atomic swaps in one OrchardZSA bundle · github.com/cachet-zec/cachet, docs/adr/004-atomic-swaps.md                                             |
| ZSA testnet announcement | Zcash community forum, August 2026                                                                                                             |
| Zakura Common            | zakura-core/common, high-performance Zcash cryptography, announced 29 August 2026                                                              |
| Halo 2                   | zcash/halo2; proving system used by Orchard, no trusted setup                                                                                  |

@closing

@cols 24,76
@noheader

| Cachet | cachetzec.com · api.cachetzec.com/api/docs · github.com/cachet-zec/cachet (MIT) · @Cachet_zec |
| ------ | --------------------------------------------------------------------------------------------- |

This document describes software, not an investment. Nothing here is financial advice, no token exists or is planned, and testnet assets carry no monetary value. The text will be revised as measurements change; the version number on the cover is the authority on which claims were current when. It is generated from docs/whitepaper/paper.md by docs/whitepaper/build.py, in the repository.

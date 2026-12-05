# Changelog

All notable changes to Cachet are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[SemVer](https://semver.org/) (0.x: anything may change).

## [Unreleased]

### Fixed

- The relay no longer reports a landed mint as rejected. Zebra commits a
  submitted block, then answers an RPC error when it cannot queue the
  block for announcement to its peers ("failed to send mined block to
  gossip task: no available capacity"). The public ZSA testnet answered
  this on 5 December 2026 for a browser mint that was in the chain, and
  the page said the relay had not taken it. The relay now treats that
  error as an answer about the announcement, not the block, and confirms
  the transaction as for any other block: the chain must move and hold it.

## [0.7.0] - 2026-12-01

### Added

- The working paper, v1.7, and its source. It is generated from
  `docs/whitepaper/paper.md` by `docs/whitepaper/build.py` (ReportLab),
  which writes the versioned PDF and the copy the console serves, byte
  for byte the same; v1.6 had no source in the repository. v1.7 corrects
  what v1.6 said about mainnet (mainnet's v6 is ZIP 229's and carries no
  ZSA; NU7 shipped without ZSA), about the roadmap (a mainnet Cachet
  waits on ZSA being carried over to the Ironwood pool, it does not
  retarget by configuration), about ZIP 227's display rule and about
  ZIP 227's names (Asset UUID), and describes the deployment of
  1 December 2026 with that day's registry figures. The v1.6 errata are
  gone with it.

- The issuer beside every name: the key's first and last four hex digits
  and a small glyph drawn from the rest, in the registry list and
  gallery, the lookup, the swap pickers, board and summaries, the wallet,
  the landing and under an asset page's title. ZIP 227 binds a name to an
  asset id, not to an issuer, and tells wallets not to show a description
  alone as a name: anyone can seal any name.
- Names several listed assets carry are flagged on the swaps page ("N
  assets carry this name: check the issuer"), and posting or taking an
  offer on one first shows the full asset id and issuer key. Among equal
  names, the first minted is offered first.
- `scripts/mirror.py --expect-key`: the snapshot's signature is checked
  against an operator key obtained out of band (the public instance's is
  built in), never against the key the same response carries.

- The maker sees the transaction it countersigned, and the block it
  landed in. Its engine reads the id from the taker's transaction (a v6
  txid leaves proofs and signatures out, so countersigning does not
  change it): nobody has to tell the maker which transaction to look at.
- A swap's transaction page names the board offer it filled, both sides
  with their images and amounts. The registry reads the id the swap will
  have when the maker countersigns, and links the two only once the chain
  holds that very transaction; the offer then closes on the chain's word.
  A maker taking the units back is never mistaken for a fill. The terms
  shown are the offer's, public on the board; the two parties stay
  encrypted. Migration 14 adds the fills table.

- A listed offer is answered from any Cachet page of the tab, not only
  the swaps page: the maker can go on minting or browsing, a mark on the
  Swaps link says the offer is live (and when it was filled), and the
  browser warns before a reload takes it down. With the permission asked
  when posting, a system notification says when a taker answers and when
  the swap landed, so the tab can stay in the background.
- Units left in a swap slot (a reload, a closed tab) can be put back on
  the board in one step, with new terms, without moving them again.

- "Look up an asset" suggests assets as you type: a name, part of a
  description, or the start of an asset id or issuer key, eight at most,
  sealed names first, each with its image and supply. A whole id or a
  link is looked up exactly, as before, and still finds what a reset took.

### Changed

- Amounts are whole units up to 2,100,000,000,000,000 (the transaction
  builder's limit per output, see Fixed), checked before anything is
  proved or moved; an offer's terms are checked before its units go to
  the swap slot.
- A shared asset card no longer says "verified in your browser": it says
  the asset page checks, names a free-text label as such and carries the
  issuer's fingerprint. A kept asset says its content is as kept by the
  registry, not re-derived.
- ZIP 227's current terms: the 64-byte value is the Asset UUID (it was
  the Asset Digest in earlier drafts; the API field keeps the name
  `asset_digest`), and Cachet's asset id is the encoding of the Asset
  Base. The asset page, the registry spec, the README and the verify
  engine say so.
- The README says what QEDIT's `Nu7` is (their name for the ZSA
  activation on their chain, not mainnet NU7, which activated in
  November 2026 without ZSA), states the protocol boundary as the code
  has it (the protocol crates import the forks, not `chain` alone), and
  stops promising that mirroring needs no trust: `mirror.py` checks the
  snapshot under a pinned key and re-hashes the bundles, the asset pages
  check the descriptions.
- docs/SETUP.md no longer patches Zebra: the protocol-version crash is
  fixed upstream (QED-it/zebra#183) and CI stopped patching in 0.6.0. The
  vendored librustzcash README names the rev it holds (`c5c232db`), and
  ADR-000, ADR-001 and ADR-003 say what has moved on since they were
  written.
- The threaded mint engine is built with a dated nightly
  (`nightly-2026-11-30`, `CACHET_NIGHTLY` to override) and
  `wasm-bindgen-cli` installs with `--locked`, so a rebuild gives the same
  engine tomorrow. CI turns Turborepo's own telemetry off
  (`TURBO_TELEMETRY_DISABLED`), next to Next.js's.

- The swaps page, redrawn. The board reads like an order book: each side
  of an offer with its sealed image, amount, name and supply state, the
  rate between them, the time left. The form picks "you give" among what
  the wallet holds and "you want" among the registry's names, both with
  images, and its fields line up. A posted offer shows as such, with its
  status, until it is filled or cancelled ("Cancel offer" brings the units
  back to the wallet). A taker sees what it holds of what the offer asks
  before proving anything, and cannot start a swap it cannot pay.

- A seed generated in the page starts its wallet at the current block:
  it can own nothing earlier, so its first scan reads only the blocks
  that follow instead of the whole chain. The page asks the registry for
  the Orchard tree after the tip (`GET /api/v1/chain/orchard-tree`, the
  same answer for every caller at that tip) and the engine checks it
  against the root the node reports. A seed pasted in still reads the
  chain from its first block.
- A browser wallet reads the chain about three times faster: on the first
  1,000 blocks of the public testnet, the wasm engine's work drops from
  26.8 s to 8.1 s (5.7 s to 1.3 s natively). Its viewing keys are derived once per scan instead of
  once per transaction, and the four swap slots, which only ever receive
  what the wallet itself moves there, are tried only on transactions that
  spend one of the wallet's notes, and never on issuance. The engines are
  rebuilt.

- Labels read in the body face, in sentence case, without letter-spacing:
  the testnet tag, the footer's headings, the node readout, the swap
  board's columns, the reference's section names and the transaction
  page's captions. The swap page's heading is "Swap board" without the
  small capitals above it.
- Meta lines are sentences instead of strings joined by middle dots (the
  footer's promise, the swap board's testnet notice, the 404, the asset
  page's hash hints), and links and pagers say their verb without an
  arrow glued to it.
- The rest of the console follows: step titles are numbered "1. Issuer
  identity" rather than "1 · Issuer identity" (mint, swaps, terms), and the
  engine readout, an asset's history, the swap slots and the operator's
  lists read as comma-separated lines.
- Every colour the console draws comes from the theme. White and black
  overlays are the ink and a new green-leaning `shade`; the card, field,
  button, popover and lightbox shadows, the card sheen and the landing's
  glow are named tokens. Nothing changes on screen. The social cards and
  the app icon keep literal colours, since the image renderer cannot read
  CSS variables, and the QR code keeps pure black on white for scanners.

### Fixed

- Sending or burning more than 2,100,000,000,000,000 units of an asset in
  one output, or keeping that much as change, no longer crashes the
  browser's mint worker: the transaction builder takes output values as
  ZEC amounts, capped there, while a ZSA note carries any 64-bit amount.
  The engine and the server wallet refuse it with that reason. The mint
  engines are rebuilt.
- A swap is announced, on both sides, only once the chain shows its
  transaction in a block. The board's "closed" is the taker's word; the
  maker's page now follows the transaction it countersigned, and says
  when the offer expired or the countersigned swap can no longer land, so
  the units can be cancelled back.
- Backups that failed looked like backups. The daily dump piped
  `pg_dump` into `gzip` without `pipefail`: a failed dump left a small,
  valid, empty file, and after a week the rotation had deleted every good
  one. The job now keeps a dump only once every table is in it, fails the
  unit otherwise and leaves the older dumps alone; `pull-backup.sh`
  refuses a dump without the bundle table. It also dumps the persisted
  mint pause and the record of filled swap offers. Re-run
  `server-setup.sh` on an existing host to install it.
- Wallet scans and new wallets cost the QEDIT node less:
  `GET /api/v1/chain/transactions` and `GET /api/v1/chain/orchard-tree`
  read the chain tip cached for two seconds instead of asking the node
  for a block template on every request.
- Two error messages no longer carry a run of spaces in the middle.

- The server waits for the database it was given, and no longer runs
  without it. With `CACHET_DATABASE_URL` set, it retries the connection
  for a minute, then exits so its supervisor restarts it. It used to start
  in scan-only mode and stay there: after a host reboot the public
  registry came up three seconds before Postgres, and its listings hung
  for two and a half days while `/healthz` stayed green. With the variable
  unset (a developer without Postgres) the scan-only fallback is
  unchanged. The uptime probe now asks the registry for a listing, and the
  smoke check gives each request twenty seconds instead of waiting forever.
- The README's honest-scope note says where ZSA stands: not on mainnet
  and not part of NU7. Mainnet has had a v6 transaction format since
  NU6.3 (ZIP 229, Ironwood), but it carries no ZSA bundles; the v6 Cachet
  builds is the one the withdrawn ZIP 230 specified. SECURITY.md adds
  that with Orchard sealed since NU6.3, ZSA has to be carried over to the
  Ironwood pool before a mainnet Cachet exists to retarget.
- The README's testnet link points to QEDIT's own announcement of the
  network Cachet runs on (`rpc.test-zsa.org`). It used to point to the
  forum thread of the community ZSA testnet at `zsa.methyl.cc`, a
  separate network not run by QEDIT.
- The landing's registry, steps and notice show without JavaScript. Their
  scroll entrance hid them from the server-rendered HTML on, so a page
  whose scripts failed stayed blank below the hero; they now hide only
  once an inline script has marked the page as scripted.
- Fields and ghost buttons have an edge you can see: a new
  `--color-field-edge` holds 3:1 against the ground, the surface and a
  field's own fill, where the old hairline measured 1.4:1.
- The "Seal at mint" switch slides its knob with `translate` instead of
  animating `left` through `transition-all`, and stands still under
  reduced motion.
- `deploy.sh` no longer ends with warnings that `POSTGRES_PASSWORD`,
  `CACHET_SEED_PHRASE` and `CACHET_SNAPSHOT_KEY` are unset: its closing
  `docker compose ps` now reads `.env.prod` like the `up` before it. The
  stack always had its secrets; only the check parsed the file without
  them. DEPLOY.md's operations commands pass `--env-file` the same way.

### Security

- The proxy keeps no visitor addresses either. Caddy writes no access log,
  but its default logger still wrote an error line for each failed request
  (a 502 while a container restarts, say) carrying the client's address,
  port and headers, kept in the container's log. The shipped Caddyfile now
  deletes those fields before the line is written; status, error and path
  stay. PRIVACY.md P2 covers the proxy.
- An asset page shows a name, an image or sealed text only once it
  derived the asset id from the issuer key and the description. A
  registry serving no issuer key, or one the engine refuses, gets "cannot
  be checked", never a check left pending; a description that does not
  derive the id gets the id and a red warning, nothing it carries. No
  green badge before the derivation: "metadata verified" on its own used
  to show, and so did a forged name next to a failed check.
- The public instance's memory no longer grows with the chain. The block
  page cache wallet scans read from had no bound and was filled from
  height 1; it now holds 96 MiB by default (`CACHET_BLOCK_CACHE_MB`, `0`
  caches nothing), drops the oldest blocks first, and is warmed from the
  tip down only as far as that budget goes. A page of
  `GET /api/v1/chain/transactions` also ends at about 4 MiB of
  transactions (never before its first block), served from the cached
  blocks without copying them.
- Request bodies are sized to what each write path carries: the relay
  takes 256 KiB (a swap, the largest transaction the console builds, is
  under 200 KiB as hex) and metadata uploads 320 KiB (the largest valid
  bundle, escapes included), instead of 1 MiB for both. Past the cap both
  answer `413 payload-too-large` as a problem document. `external_url` is
  capped at 2,048 bytes.
- Uploads are bounded in bytes, not only in count: one address uploads at
  most 16 MiB of bundles per half hour, the collector's grace
  (`429 upload-budget-spent` past it). What an upload adds counts toward
  the 512 MiB orphan pool at once, so the cap holds before the
  collector's first pass after a restart and between passes. An upload
  whose envelope cannot be composed (a name too long once escaped) is
  refused before anything is stored, instead of leaving an orphan.
- One address lands at most a quarter of the breaker's threshold in five
  minutes (10 of the default 40, was half): three addresses together
  paused the instance, it now takes five; a smaller share would refuse a
  single visitor trying the console. A relay still counts when its
  client hangs up: from its turn on it runs on a task of its own, so a
  mined relay is always counted by the breaker and kept in the client's
  share.
- Swap takes are verified within a budget: at most half the instance's
  cores check proofs at once, and past that a take answers `503 busy`
  instead of queueing on every core. A take is checked cheapest first
  (size, signatures, then the proof), and one with more than 32 actions
  is refused before anything is verified.
- One countersignature never authorizes two spends. A take with another
  action under the key the maker signs for is refused, by the maker's
  engine and by the board: the maker's one signature would have spent a
  second note of its swap slot too. The engine also signs only while the
  slot holds exactly the offered note. The mint engines are rebuilt.
- Names are cleaned wherever they are shown: sealed names and free-text
  descriptions now lose control and bidirectional characters as foreign
  names did, and every name loses the zero-width ones (U+200B-U+200D,
  U+2060, U+FEFF), in the API and the console alike. An envelope counts
  as sealed only when its hash is 64 lowercase hex characters, as Cachet
  writes it.

- SECURITY.md records the halo2_gadgets soundness advisory as resolved:
  the stack moved to the fixed circuit in 0.6.0, and no advisory is
  accepted any more. CONTRIBUTING.md and the Dependabot policy stop
  saying the lockfile holds yanked crates; none remains.
- The index holds every amount the chain can carry. Amounts were stored
  as `BIGINT` while the chain's are unsigned 64-bit: one mint above
  2^63 - 1, or mints of one asset adding up past it, failed the fold that
  carried them, and the index stopped at that block for every asset. A
  collection summing past it made `/api/v1/collections` fail the same
  way. Migration 15 widens the three amount columns to `NUMERIC`; the
  first start after the upgrade rewrites `assets` and `asset_events`.
  Past 2^64 - 1 a supply or a collection total reads as that maximum.
- The maker countersigns only a swap that expires soon. A take whose
  transaction never expired (expiry height 0), or expired far ahead,
  passed every check: the maker's page signed it unattended, and the
  taker held a complete swap to relay whenever the rate suited it, for as
  long as the units stayed in their slot. The engine now takes the
  chain's tip when it countersigns, and refuses a take that never expires
  or expires more than 44 blocks past it (the 40 a swap is built with, 4
  of margin). The mint engines are rebuilt.
- One client can no longer pause the instance. The relay breaker counted
  a relay before the node had seen it, so one address sending bytes that
  are not a transaction, at the ten relays a minute it is allowed, passed
  the threshold of 40 in about four minutes: the relay, uploads and the
  swap board answered 503 for half an hour, and again each time the
  instance reopened. The breaker now counts only relays the node
  accepted, and one address lands at most half the threshold in five
  minutes (20 by default; beyond, `429 relay-budget-spent` for that
  address alone), so the pause takes a crowd. The relay that passes the
  threshold has landed and is answered as such; those waiting behind it
  get the 503. `CACHET_RELAY_BREAKER=0` turns the share off with the
  breaker.
- The Discord webhook's URL no longer reaches the log when the notice of
  an automatic pause cannot be delivered: that line leaves it out, like
  the two other webhook paths.
- rustls 0.23.46 (RUSTSEC-2026-0346 to 0349: TLS secrets in `Debug`
  output, data sent on after an ECH rejection, a certificate
  decompression that allocates before authentication, a downgrade of the
  key exchange; used by the database client), rustls-webpki 0.103.16 and
  webpki-roots 1.0.10 (RUSTSEC-2026-0382 and 0381, distrusted
  intermediates still accepted), tokio 1.53.3 (RUSTSEC-2026-0386,
  `AsyncFd` constructors that break I/O safety). `server/Cargo.lock`
  moves these four crates and nothing else.

## [0.6.0] - 2026-10-07

### Added

- The swap board checks an offer's anchor against the chain: it takes an
  offer only on the Orchard root of one of the last blocks (read from the
  node, cached a few seconds), lists it while takers' wallets can still
  build on that root with ten blocks to spare, then reports it `stale`.
  The maker's open page posts it again on the current root by itself. A
  take on an anchor no wallet can reach is refused before its proof is
  checked. Closes the limit ADR 004 left open.
- Swaps have their own page: `/swaps` shows the board, and under it the
  wallet and the make/take form, so taking an offer no longer jumps to the
  end of the mint page (old `/mint?take=` links forward there). The seed is
  held by one in-memory browser wallet shared by the mint and swap pages:
  moving between them keeps it, a reload still forgets it, and nothing
  stores it. The form scans before offering a choice, shows what is held,
  suggests the registry's named assets for "you want", and drops the
  browser's spinner arrows and select chevron for the page's own.
- Asset pages list the open board offers that give or ask for the asset,
  and link to `/swaps?want=<asset id>` to ask for it. The board is fetched
  whole, the same request on every page.
- The registry listing can be ordered by recent activity
  (`order=active`): latest issuance, burn or seal first. Assets carry
  `last_height` (migration 0013); shielded transfers are invisible and
  never count. The console's registry gains this order and a gallery
  layout of sealed images.
- Swap board hardening: a take holds an offer only once the registry has
  checked it is a real answer (the offered note spent on the offer's
  anchor, proof and binding signature valid, the taker's spends signed),
  so blocking offers costs a real proof over real notes. The maker's page
  releases a take it refuses (`DELETE /api/v1/swaps/{id}/take`), the hold
  drops from ten minutes to two, and a client may post six offers an
  hour. The verifying key is built at startup.
- A public swap board (`/swaps`, `/api/v1/swaps`): makers list offers,
  takers take them, and the three messages of a swap pass through the
  registry instead of by hand. The registry holds messages, never keys: a
  take is read back only by the maker and a countersignature only by the
  taker, each with the capability token its author was handed. The
  maker's page answers takes by itself (its engine checks each one against
  the offer before signing), so an offer stays on the board only while
  that page is open. Offers expire (24 h by default, 72 h at most), at most
  200 are open at once, and old ones are swept. New table `swap_offers`
  (migration 0012).
- Atomic swaps between two browsers: one OrchardZSA transaction carries
  both sides' spends and outputs, so a trade lands whole or not at all.
  The mint page's Swap section makes an offer (the units wait in a
  one-off swap slot; withdraw to cancel) or takes one; three messages
  pass between the pages by hand. The taker proves the whole swap, the
  maker checks the transaction against its offer before countersigning.
  Protocol in `crates/swap` and ADR 004; tested natively (proof and every
  signature verified) and end to end with two browsers on regtest.
- `server/vendor/orchard`: QED-it orchard `cf801a5` with an accessor
  patch (a spend's `alpha`, and the parts of a partially signed bundle) so
  a counterparty can sign its own spend in a bundle someone else built.
- The browser wallet checkpoints every scanned block, so a spend can be
  witnessed against any of its last 100 roots, and two scans of the same
  blocks no longer reset it.
- Asset pages show the asset's ZIP 227 Asset Digest and description hash,
  derived in the reader's browser by the verification engine and shown
  only once the asset id it derived matches. The digest is the 64-byte
  form ZIP 227 suggests wallets exchange.
- A Share section on asset pages: a QR code of the page link, or of the
  Asset Digest once it is derived, with the value beside it to copy. The
  code is drawn as plain SVG from `uqr` (no dependencies of its own),
  dark on white so any scanner reads it.
- Seal a supply without minting: on an asset whose supply is still open,
  "Seal the supply" opens the mint page bound to that asset. Only the seed
  that issued it can sign, and the transaction issues zero units with the
  seal set: an issue action with no note that finalizes, which consensus
  accepts. Sealing no longer costs one extra unit.
- A supply ledger on asset pages: issued, burned, in circulation, and the
  block the supply was sealed at, with the running supply after each event.
- `GET /api/v1/transactions/{txid}` and the page `/tx/{txid}`: what a
  transaction published about ZSAs, decoded from its bytes (issuer, assets,
  units, seals, first-issuance reference notes, burns). Transfers stay
  encrypted and show only their action count; issue-note recipients are
  left out. Each event of an asset's history links to it.
- `packages/registry-spec/vectors/zip227-identity.json`: issuer and
  description pairs with their description hash, Asset Digest and asset
  id, for other wallets and explorers to check against. The engine's tests
  and the CI wasm smoke test recompute them from the shipped module.
- The Discord webhook, when set, also hears from the chain: once when the
  node has been unreachable for five minutes, once when it is back, and
  once when the chain went backwards, a reset. Never twice for the same
  event.

### Changed

- The browser wallet scans the chain in pages of 100 blocks instead of 25,
  with no pause between them, and downloads the next page while the
  worker reads the current one. The swap form says how far a scan has
  come, block by block.
- The swap form's "you want" is a search over the registry's names, with
  the sealed image and a short id for each, then shows the chosen asset as
  a card; a pasted id still works. On the swaps page, the two steps line up
  side by side.
- The README, the API reference page (which now lists the swap board's
  routes) and the working paper, v1.6, describe this release. The paper
  adds the swap, the board and the identity work, and drops figures that
  had aged.
- The protocol stack moves to the line with the fixed Orchard circuit
  (halo2_gadgets 0.5): orchard 0.14 at `cf801a5d`, librustzcash `c5c232db`
  (zcash_primitives 0.28), sapling-crypto 0.7, QEDIT halo2 `ef3d0ba2`. The
  three wasm engines are rebuilt on it. Proofs from this build verify on
  nodes built from QEDIT's `zsa1` line (Zebra 5.2.0) and are rejected by
  the older testnet node; an instance must point at a node of that line.
  CI's regtest node is now built from `zsa1` too, and the protocol-version
  patch it carried is gone since QED-it/zebra#183.

- The landing's engraved watermark starts drawing as soon as the page
  shows, and sweeps outwards in about seven seconds instead of eleven.
- The landing's opening paragraph says what you can do in plain steps:
  create, issue, send or burn, then what stays public and what stays
  shielded.
- The landing's registry rows are filled with sealed names only. A
  free-text label is whatever its issuer typed; the console still lists
  every asset.
- The mint receipt ends with a button to the asset, and a page reached
  from it waits for the next block instead of saying the asset is unknown.
- The operator page shows hidden entries a page at a time, with a filter
  on key, reason or kind.
- When the operator pauses minting, the landing and the console say so,
  and the landing points to what survives a reset. The mint page's pause
  notice no longer claims the chain is unaffected.

### Fixed

- An offer posted right after the block that funded its swap slot is no
  longer refused as "not built on a recent Orchard root": the board's
  roots, cached a few seconds, are read from the node again before an
  offer is refused, and every block the instance submits refreshes them.
- Rebuilt engines reach returning browsers at once. The cache-busting
  version on the engine URLs is now derived from the engine files by
  `--write-manifest`, written into both loaders, and checked by CI, so a
  rebuild can no longer ship while browsers keep the old circuit for a day.
- The mint receipt's labels stay whole when the asset id wraps to a
  second line.
- A read never folds the index itself any more. It used to catch up a few
  blocks on its way to an answer, and the commit at the end of that fold
  is what a busy disk turns into seconds: during a minting spree, one
  listing out of many took forty seconds. A read now wakes the background
  sync and waits for its fold for at most a second and a half, enough for
  whoever just minted or burned to see it on the next page, then answers
  from the index as it stands.
- The background sync has the loop to itself. The block cache warm-up
  and the bundle sweep ran on the same loop, and a warm-up that walks the
  whole chain after a restart held the next fold back for minutes.
- Index folds commit without waiting for the disk to confirm them. The
  index is a projection of the chain and its checkpoint travels in the
  same transaction, so a commit lost to a crash is simply refolded.
  Bundles and moderation keep the durable default.
- The Discord webhook's URL, which is its secret, no longer appears in the
  log line that reports a failed delivery.

### Security

- rustls 0.23.45 (RUSTSEC-2026-0285, TLS 1.3 handshake messages accepted
  across encryption levels; used by the database client). Development
  dependencies brace-expansion and js-yaml moved to patched versions, so
  `pnpm audit` is clean. The console no longer sends `X-Powered-By`.
- Next.js 15.5.26: the hardening release that accompanies the 22 September
  advisory on the social card renderer. The 15.x line was not exposed to the
  remote code execution; the card renders asset names, so the hardening is
  taken anyway.

## [0.5.0] - 2026-09-22

### Changed

- A new visual identity: a deep green ground with a copper accent, Bodoni
  Moda for display with Hanken Grotesk and DM Mono, and a new mark, the
  scalloped edge of a pressed seal around an open ring that reads as a C.
  The favicon, the home-screen icon, both social cards, the README banner
  and the working paper all carry it; the seal's outline is defined once
  and drawn from there. The bundled OpenGraph fonts changed accordingly.
- Working paper v1.5 (22 September; v1.4 of 4 September described the
  write-path adjustments): same text made true again after the
  testnet reset. The registry figures are re-measured, the pipeline proof
  it cites is an asset on today's chain (the first one is named for what it
  now is, a test vector from a chain that was reset), activation is "not
  scheduled", and the page-authenticity note no longer says a node takes
  these transactions directly. The cover says which release it describes.
- The continuity page and the mint page no longer say a re-mint gets a new
  asset id: an id is derived from the issuance key and the sealed
  description, so the same seed and the same content give the same id.
  The continuity page's quick start now starts the API as well.
- The production compose file reads `CACHET_CORS_ORIGIN` from `.env.prod`
  instead of hard-coding the public instance's origin.
- A mint no longer pays the wallet's default address. An issuance writes
  its first recipient in clear on chain, so issued units now go to a
  dedicated diversified address of the minter's own wallet, which cannot
  be linked to the address a person shares to be paid. The wallet finds
  issued notes by key, at any of its addresses, so assets minted before
  still show up. Browser engine and server both; the wasm engines were
  rebuilt. PRIVACY.md (P8) and the working paper say what an issuance
  makes public, and the landing reads "balances, transfers: shielded"
  instead of "holders visible: 0".
- Motion, each piece tied to something the page means and all of it still
  under reduced-motion settings: the watermark draws itself and turns with
  the scroll, the four steps hang on a thread that is drawn as
  the reader goes down, the asset count counts up, list rows settle one by
  one, the seal's edge clicks round under the pointer, a check draws its
  tick when it really passes, "Sealed forever" is written once, and a mint
  shows its real steps as a gauge instead of a line of text. No library.
  The landing's watermark is never finished: ring after ring it draws
  itself, stands a while, is carried off past its own end and starts
  again, while its two sets of woven ellipses turn against each other. The
  mark's C sits in its inner ring, cut as a band of fine lines and drawn
  last. It is also easier to see.
- An open supply reads "Issuer can mint more" in the same engraved words as
  a sealed one, on the asset page and on its social card: no badge.
- The registry list, an issuer's page and the landing's count ask for what
  they show, a page or a figure, instead of the whole listing: the cost of
  a visit no longer grows with the registry. `GET /api/v1/assets` takes
  `offset`, `q`, `issuer`, `supply` and `order`, and says how many assets
  there are in three headers; without parameters it still returns
  everything. Listings carry an `ETag` and answer `304` when nothing
  changed. What is typed in the registry filter now reaches the registry
  (PRIVACY.md, P8); holdings are still named from the whole listing.
  With an index, the database answers the page: filters, order, page and
  counts are one question to Postgres, whose answer is tested against the
  same question asked of the whole listing in memory. Each part of that
  question is one an index answers: "named first" walks a rank kept on the
  asset, text search uses trigrams (`pg_trgm`), an id or issuer prefix is
  a key range, and whether a bundle holds an image is noted when it is
  stored instead of read out of it per request. Migrations 9 to 11 add
  derived columns and indexes only; DEPLOY.md says how to go back.
- A read no longer asks the node where the chain is every time: a sync
  stands for the reads of the next three seconds, and a block this
  instance submits ends it at once. Reads used to queue one behind the
  other for it. A read never waits behind a catch-up either: a few blocks
  behind, it catches up itself; far behind (a restart, a chain reset), the
  background loop does, and the read is answered from the index as it
  stands. A reset no longer empties the index before refilling it: the new
  fold replaces the old picture in one transaction, so nobody sees a
  registry half rebuilt. Calls to the node time out.
- An asset's social card is drawn once and kept in memory for five
  minutes, the same card asked for at once is drawn once, and no more than
  two are drawn at a time: a caller past the short queue gets the site's
  card instead. Ids that are not asset ids share one generic card and never
  reach the registry. A change of supply or of moderation shows on the card
  within five minutes.
- An asset page no longer shows a link set by the issuer: anyone can mint,
  and the page should not carry an address it has not checked. A long
  description without spaces now wraps instead of running off the page, and
  one longer than a few lines is folded behind "Read all", so the checks
  stay in view whatever was sealed. The public history reads newest first.
- "Look up an asset" answers with the asset's row, as the registry list
  shows it, leading to its page; it takes an id or a pasted link, and finds
  an asset the chain no longer carries when its content is kept.
- Loading placeholders take the shape of what is coming (the registry's
  rows, its search and pager, an issuer's figures, the landing's entries),
  so pages no longer jump when the data arrives; rows of a page being
  replaced stay, dimmed, until the next one is there. A read-only
  deployment no longer flashes the mint form before it knows it is one.
- The first-visit banner on the console page is gone. The footer reads
  "Testnet only" and links to the support page without the address.
- Every page has a canonical URL and its own title and description on a
  shared link; an asset's link shows the asset's name and card. The testnet
  tag shows on phones too, and on an asset's social card.
- An asset page shows the name and image it verified itself, read from the
  sealed description and the hashed bundle, never the registry's own fields.
  Before signing, the mint page checks that the description it was handed
  seals exactly what was typed. The operator page only ever talks to its
  own instance.
- The mint page and the landing notice say, where it matters, that the
  chain is a test network run by a third party and that a reset takes
  every asset with it. The landing no longer says ZSAs "ship with a future
  network upgrade": they are not scheduled.
- An unverified description that is a JSON document in another tool's
  format displays its `name` instead of the whole document. It stays an
  unverified label, and the raw description is still what the page checks
  the asset id against.
- The continuity page and the README say what a chain reset means: the
  public ZSA testnet restarted from block zero on 10 September 2026, the
  registry followed the node and re-indexed on its own, and the sealed
  bundles stayed served for a re-mint under the same key.
- The public instance's write paths were adjusted to keep it running
  smoothly for everyone; a person minting from the browser notices
  nothing.

### Added

- Minting a kept asset again. A reset test network takes its assets with
  it, but the registry's journal and bundles are keyed by asset id and
  stay. `GET /api/v1/kept` lists the sealed content held for assets the
  chain no longer carries, `GET /api/v1/kept/{asset_id}` answers for one.
  The page of such an asset shows what was kept, checked against its hash
  in the browser, instead of "not found", and offers to mint it again; the
  continuity page lists them. The mint page then loads the sealed name,
  text and image as they are, locks them, and says whether the seed gives
  the same asset id before anything is signed: a seed that does not is
  refused, and so is sealed content with a field the page cannot show. The
  sealed image is never re-encoded on the way. The journal now keeps the
  issuance key beside a description, so an issuer the operator withholds
  stays withheld once its assets are gone; content journaled before this
  release for assets already lost has no key, and is withheld by
  description.
- An API reference in the site's own hand (`/reference`), drawn at build
  time from the contract the server exports: every route, its parameters,
  answers and shapes, with a `curl` line each. No documentation library
  reaches the browser. Swagger stays on the API host for trying requests.
- A support page (`/support`): the donation address, what a donation does
  not buy, and a plain warning that it is mainnet ZEC on a testnet site.
  The repository gets a Sponsor button pointing to it.
- The mint page can hand over the signed transaction instead of relaying
  it, and does so on its own when the relay refuses or cannot be reached:
  download or copy the bytes, and land them through any instance's relay.
  The page says what that takes on a testnet with no miner and no fees.
- A console can offer several registries to read from
  (`NEXT_PUBLIC_CACHET_REGISTRIES`, comma separated origins; set as
  `CACHET_REGISTRIES` in `.env.prod` for `deploy.sh`), picked in the footer;
  the list is fixed at build time so the Content-Security-Policy stays a
  short list of known origins. `CACHET_CORS_ORIGIN` accepts several exact
  origins, so an instance can be read from someone else's console.
- `scripts/restore.py` gives a mirror back to any running instance through
  the public, chain-checked routes: no database access, no operator
  permission. A lost instance comes back with the same names, texts and
  images under the same hashes.
- `scripts/verify-site.py` checks that a live site serves the mint worker
  and wasm engines committed to the repository, byte for byte;
  `console/public/engine-manifest.json` lists their hashes and CI keeps it
  in step with the files.
- Every sealed bundle has an IPFS address, derived from the hash the asset
  id already commits to (a raw-block CIDv1 is a prefix plus that SHA-256).
  `scripts/mirror.py` writes `cids.json` and gains `--ipfs` to pin verified
  bundles to the caller's own node, and the registry spec documents the
  derivation. No format change, no gateway, no pinning service: it widens
  who can hold the bytes, nothing more.
- The asset page is laid out as a register entry: the sealed image as a
  plate (an engraved pattern drawn from the asset id when there is none),
  the supply and whether it can still grow, the two browser-side checks in
  words, then the identifiers and the public history.
- Heights and transaction ids in an asset's history link to a block
  explorer when the deployment names one
  (`NEXT_PUBLIC_CACHET_EXPLORER_BLOCK_URL` and `..._TX_URL`; the
  `CACHET_EXPLORER_*` names in `.env.prod`); unset, they stay plain text.
- An uploaded image must start with the file signature of the format it
  declares (PNG, JPEG, WebP, GIF); the head of the payload is checked
  without decoding anything. A file that merely claims to be an image is
  refused at upload instead of being stored and never displayed.
- The operator page lists assets and issuers 25 rows at a time, and can
  select several assets and hide them as spam in one action: their
  issuance keys are hidden with the reason "spam", one confirmation for
  the batch, reversible under the current entries.
- The instance pauses its own write paths when relays exceed what a
  group of people can produce, tells the operator's webhook, and reopens
  on its own after a while; a resume from the operator page ends it
  early. The operator page gains a Refresh button.
- The operator page can pause and resume minting through the instance.
  Paused, the relay and uploads answer 503 and the mint studio says so;
  the chain is never involved, and the decision survives a restart.
  `GET /api/v1/chain` reports `mints_paused` so any client can honour it.
- `infra/prod/pull-backup.sh` copies the newest bundle-store dump off the
  host, checks the gzip is whole, and skips what it already has. The
  daily timer keeps its seven dumps next to the database they come from;
  this is the copy that survives the machine.

## [0.4.0] - 2026-09-04

### Removed

- Recognition of a third-party NFT descriptor convention, its manifest
  resolution route and the IPFS gateway setting that served it. The
  registry now knows two kinds of names: sealed into the asset id by the
  Cachet envelope, or an issuer's unverified free-text label. Assets
  carrying that convention's descriptors are listed like any other
  asset with a free-text description.
- Working paper v1.3 (3 September): the registry section and the
  references follow the change above; nothing else moved.

### Added

- The generated seed is masked by default (fixed-width dots, so even word
  lengths stay private), with a show/hide toggle. Copy still copies the
  real phrase while masked - the safe path is the default path, and a
  screen recording of a mint no longer exposes anything.
- The sealed image opens full size in a lightbox from the asset page;
  click or Escape closes.
- Every asset page has its own social card: the sealed image beside the
  name, the supply and the supply state, in the site's lockup. The card
  reads through the public API, so moderation applies by construction: a
  hidden issuer yields a generic card, a hidden or purged bundle a card
  without picture.
- The registry gains filters that compose with the search: supply state
  (all, sealed, open) and "named assets only".
- The landing showcase leads with the operator's featured assets
  (`CACHET_FEATURED_ASSETS`, baked at build time), then fills with the
  newest attested entries. The landing is editorial; the console still
  lists everything.
- A terms and content policy page (`/terms`), linked from the footer:
  what the instance is, what may not be uploaded, what the operator does
  about it, privacy in one paragraph, and how to report content.
- The operator page (`/admin`) lists the assets carrying content with
  their thumbnails and offers per-row actions: hide the bundle, hide the
  issuer, or **purge** the bundle. Purging deletes the bytes from this
  registry's disk (hiding only withholds them), for content an operator
  must not keep; the moderation entry stays so the same bytes are refused
  if uploaded again, and the chain commitment is untouched. Issuer keys
  are shortened, full key on hover.

### Changed

- Below-the-fold landing sections play their entrance when they become
  visible instead of at page load - an entrance played off-screen is an
  entrance nobody saw. The testnet stamp now presses itself when the
  notice is actually being looked at, the four steps settle line by line,
  and reduced-motion users get the content with no animation at all.
- The social card drops the keys line, as the landing and banner already
  did: the sentence lives where the action is.
- A finalized supply is stamped "sealed forever" in the asset card's
  corner, the same press as the landing's testnet stamp; the open state
  stays an inline chip.
- The mint studio treats a 429 from the relay as "queue", not failure: it
  waits for a slot (up to 8 times, 2.5 s apart) and keeps the proof.
- Every API error response carries `Cache-Control: no-store`; a cached
  410 could otherwise keep an unhidden bundle "hidden" in a browser.
- Working paper v1.2: the abuse-surface paragraph now describes the
  per-client throttles and their salted, process-bound key instead of a
  global budget "keyed to nobody"; the OpenAPI document declares the 429
  responses of the relay and upload routes.
- The host setup drives the daily backup from a systemd timer: a minimal
  Debian ships no cron daemon, so `/etc/cron.daily` alone ran nothing on
  the public instance for two days. Documentation reconciled with the
  code throughout (per-client numbers, trusted headers, paths, measured
  sizes).

### Security

- The Next.js image optimizer is disabled: the console never uses
  `next/image` (every image is a plain `<img>` whose bytes are verified in
  the browser), so the `/_next/image` endpoint and the sharp/libheif surface
  behind it - where two critical advisories lived in August 2026, both
  already fixed in the pinned 15.5.24 - no longer exist on the server.
- Dependabot no longer proposes the Next major: it is a deliberate
  migration done by hand with `eslint` and `eslint-config-next`, and the
  security fixes are backported to the current line.
- Write paths are throttled per client, not per instance. The global
  upload counter let one client starve every other browser mint at near
  zero cost; the relay held its lock for a full 10 s wait even after the
  node had rejected the block. Uploads are now budgeted per client, relays
  capped per client in flight, and a `submitblock` verdict is a rejection
  immediately. The key is a salted hash of the address (salt drawn at
  boot, memory only, never logged), documented in PRIVACY.md P2.
- Issuer-level moderation is applied on the description-resolution
  route too; it previously bypassed it.
- The admin token comparison hashes both sides to a fixed size first, so
  the configured token's length no longer shapes the timing.
- `.gitignore` covers every `.env*` file, not just the local variants.

## [0.3.0] - 2026-09-01

### Added

- **The asset id itself is verified, in the browser.** An asset page
  re-hashed the metadata bundle against the `sha256` inside the on-chain
  description and called that "trust the math, not the registry". Nothing
  checked the description, so a registry serving a fabricated description
  with a matching fabricated bundle passed with a green badge. ZIP 227
  makes identity derived rather than assigned, so the page now recomputes
  the asset id from the issuance validating key and the description it was
  served, and compares it with the id it asked for. A registry can serve
  any description; it cannot serve one that derives the right id.
  The check covers every asset with a description, so free-text names
  are checkable too, not only sealed ones.
- `cachet-verify-engine`: a second, much smaller wasm module (247 KB
  against the mint engine's 4 MB) carrying the derivation and nothing
  else - no Halo2 circuit, no keys. Loaded once per session, only when
  there is a description to check. Its derivation is tested against a real
  asset confirmed at testnet height 520.

- **A continuity page** (`/continuity`) answering the question infrastructure
  gets asked and rarely answers: what happens if this instance disappears.
  States what would be lost, what would not, and how to take over — with
  the self-hosting and mirroring commands, and the honest remainder that a
  successor inherits neither the domain nor the signing key.
- `GET /api/v1/assets?resolved=true` narrows a listing to assets whose
  description is known. The landing showcase uses it: most of this testnet
  is script-minted under a shared demo key with no description, so an
  unfiltered showcase was five rows of hex.
- The files a public site is expected to serve: `robots.txt` (with the
  sitemap pointer), `sitemap.xml` (entry points only — asset pages change
  with every block), and an Apple touch icon, which Safari probed on every
  visit and turned into a console error. The site origin behind them is a
  build argument (`CACHET_SITE_URL`) like the API origin, so a fork's
  robots.txt stops pointing crawlers at this deployment.

### Changed

- The registry list orders assets whose name is attested first (sealed,
  then unverified label, then unresolved). Reordering, not
  filtering: every asset stays listed, the count is unchanged, and one
  click returns to strict chain order.
- The verification badge states what was actually established - full
  verification, description only, or bundle only - instead of one fixed
  sentence. An asset id mismatch outranks a bundle mismatch, because it
  makes everything under it moot.
- One word no longer means two things. "Sealed" named committed metadata
  on the landing and finalized supply everywhere else, which is exactly
  how a reader concludes an unsealed asset has editable metadata (it does
  not — the description hash derives the asset id). The landing step is
  now "Bind"; both supply states are stated instead of one being the
  absence of a stamp ("sealed forever" / "issuer can mint more" on the
  asset page, "sealed" / "open supply" in the list, the open state in
  the attention colour since it carries dilution risk for the holder); and
  reissuing announces itself before proving and on the receipt instead of
  silently adding units to an existing asset.
- Names in the landing showcase carry their provenance visibly
  ("unverified") — the anti-phishing display rule applied where only
  typeface used to carry it.
- The navbar and footer GitHub links land on the repository rather than
  the organization page.
- Working paper v1.1: every engine measurement re-taken after three
  rebuilds had drifted them (4.0 MB module, 1.56 MB zstd on the wire,
  74 percent; load restated as 24 ms warm / ~0.5 s cold); the provenance
  point made with a chain-wide aggregate instead of naming one project's
  batch; issuer moderation verbs added to the CLI listing; P1–P8; and no
  heading is ever the last thing on a page.
- Documentation reconciled with the code as it ships: the three
  non-chain-derivable tables named consistently everywhere, the GC
  keep-set described as the resolved description journal (what the code
  does) rather than "on-chain assets" (what it does not), and DEPLOY's
  one-time setup no longer omits the third mandatory secret.
- CI actions moved off the Node 20 runtimes before their removal
  (checkout v7, setup-node v7, cache v6, upload-artifact v7,
  pnpm/action-setup v6), with automatic package-manager caching opted out
  in the one job that installs no package manager.

### Fixed

- The verification engine was served with `max-age=0`, so every asset
  page revalidated 247 KB per visit. Same cache rule as the mint engines
  now (an hour, plus a stale-while-revalidate day).
- The mint page printed eight copies of a wasm-bindgen deprecation
  warning — one per spawned thread — from the generated rayon worker
  bootstrap. Same call, object form, silence; re-applied by the engine
  build script so the next rebuild does not undo it.
- In attested order the ledger index counted down from the registry
  total, labelling the best-attested assets as the chain's newest. Rows
  are numbered by rank there; the countdown remains only in chain order,
  where it is true.

### Security

- The four postcss advisories are resolved rather than accepted: `next`
  pins postcss 8.4.31 exactly, so the patched line was unreachable until
  a pnpm override reached it. Verified against the build and the
  end-to-end suite.
- The critical halo2_gadgets soundness advisory (under-constrained base
  in variable-base scalar multiplication) is now described in SECURITY.md
  as what it is, with the exposure reasoning stated so a reader can
  disagree with it. The full migration to the fixed circuit is built and
  tested on `chore/bump-qedit-stack` — blocked on consensus, not on this
  repository: the fix changes the verifying key, and the deployed testnet
  still verifies with the old one. Reported upstream (QED-it/zebra#164).

## [0.2.0] - 2026-08-31

Community metadata: anyone can now seal a description and an image
into an asset id from their browser, bounded by a chain-anchored
storage sweep rather than by a restriction.

### Added

- **`scripts/mirror.py`**: mirrors any Cachet registry in one command,
  dependency-free. It re-derives the snapshot digest, verifies the
  operator's Ed25519 signature when `cryptography` is available, and
  re-hashes every referenced bundle against the commitment in its asset
  id — bytes that do not match are refused and the run exits non-zero.
  The "any mirror can serve it, any client can verify it" claim is now
  executable rather than described.

- **Community mints with sealed descriptions and images**: the browser
  mint studio now uploads full metadata bundles, and the public
  read-only instance accepts them. The storage abuse bound is
  chain-anchored: a garbage collector sweeps any bundle that no resolved
  asset description references after a 30-minute grace, a global
  upload budget and a 512 MB orphan-pool cap bound the transient window,
  and a daily host cron backs up the bundle store. Durable storage
  therefore always costs a real zero-knowledge proof and leaves a
  public, attributable trace.

- **Issuer-level moderation and a token-gated admin surface**: the
  operator denylist gains an `issuer` kind (hides every asset under an
  issuance key from listings; direct fetches answer 410), and — when
  `CACHET_ADMIN_TOKEN` is configured — a Bearer-authenticated
  moderation API plus a console `/admin` page (token held in memory
  only). Unset, the admin routes answer 404: the surface does not exist.

- **Mint notifications**: with `CACHET_DISCORD_WEBHOOK` set, a mint
  relayed through the instance posts its asset ids and txid (public
  chain data, never a client address) to a Discord webhook.
  Documented in PRIVACY.md P8; off by default.

- **Browser transfers and burns**: the mint studio now carries a full
  wallet. The page fetches raw blocks (`GET /api/v1/chain/transactions`,
  public data identical for every caller) and scans them locally in the
  WASM module — trial decryption, nullifier tracking and Merkle
  witnesses never leave the page, so the server cannot learn which notes
  are the user's. Spends (transfer to any unified address, or burn) are
  proven and signed in the page; the relay now accepts Orchard-bundle
  transactions alongside issuance. Note tracking lives in the new shared
  `cachet-notes` crate (server wallet + browser wallet, one
  implementation).
- **Signed registry snapshots** (`GET /api/v1/snapshot`): a
  deterministic export of every known asset, sealed under the operator's
  Ed25519 key (`cachet-server --generate-snapshot-key`,
  `CACHET_SNAPSHOT_KEY`). Mirrors serve the file as-is; anyone verifies
  it from the wire fields alone. Format and verification procedure in
  the registry spec.
- **Threaded, key-cached browser proving**: a second engine build proves
  over shared-memory wasm threads (COOP/COEP served site-wide), and a
  vendored 30-line patch to zcash_primitives caches the Orchard proving
  key per session, warmed while the user fills the form. Measured: a
  warm mint proves and signs in 5.6 s vs 43.4 s single-core (7.7x).
- **CI wasm job**: both engine variants build in CI from the same script
  as the local Docker wrapper, plus a Node smoke test of the module.
- End-to-end coverage of the browser lifecycle (mint → local scan →
  transfer → burn) against a real regtest chain.

- **Browser mint studio** (`/mint`): seeds are generated and held in the
  page's memory, ZIP-32 derivation, transaction building, the Halo2 proof
  and the BIP-340 signature all run in a Web Worker via the new
  `cachet-mint-engine` WASM module (the QEDIT stack compiled to
  wasm32, single-core halo2 fallback). The server gains
  `POST /api/v1/relay`, which accepts a fully signed issuance transaction
  and mines it: it can refuse, it can never alter, spend or impersonate.
  Open on read-only deployments by design — read-only means "this
  instance signs nothing", and relayed transactions are signed by the
  sender's own browser-held key. After relaying, the page teaches the
  registry its own description through the hash-verified resolution
  endpoint. Verified end to end on regtest: a browser-born issuer key
  minted a sealed supply-1 asset, distinct from the server's identity.

### Fixed

- Issuer-level moderation could never be stored: the moderation table's
  CHECK constraint predated the `issuer` kind, so every issuer hide — the
  admin panel's default — failed against Postgres. Migration 0007 widens
  it (the in-memory store used by tests has no constraint, which is why
  the suite never caught it).
- The bundle sweep treated an empty description journal as "everything is
  garbage" and deleted the whole store: in SQL, `NOT (x = ANY('{}'))` is
  true for every row. A journal that was merely missing — restored dump,
  migration in flight — would have cost bytes the chain cannot
  regenerate. The sweep is now skipped rather than trusted.
- A mint whose description-resolution call failed lost its sealed
  description and image within the hour, silently: the call was
  fire-and-forget through a `.catch` that never fires for HTTP errors. It
  retries, and surfaces the exact bytes to re-resolve with if it cannot.
- The signed snapshot and per-asset event log ignored issuer moderation,
  so the operator would have signed content they had just withheld.
- `GET /api/v1/assets` could 503 for the whole registry if a single
  stored row was not valid UTF-8 (`convert_from` raises).
- The instance-wide upload budget was 30/minute, low enough for a
  workshop of ten to hit and for one client to block everyone. It is a
  600/minute backstop now; the orphan-pool cap remains the storage bound.
- Image compression flattened transparency onto black when falling back
  to JPEG.

### Security

- Admin tokens shorter than 32 characters are refused at startup (warn
  and stay disabled) rather than accepted and guessable.
- Admin moderation validates key length per kind: a truncated asset id
  used to answer 204 and hide nothing — a silent moderation failure.
- The moderation CLI gained `hide-issuer`/`unhide-issuer`, so losing the
  admin token no longer means raw SQL.
- `Bearer` scheme matching is case-insensitive (RFC 7235).

## [0.1.0] - 2026-08-30

First public release, live at [cachetzec.com](https://cachetzec.com) as a
read-only instance on the public ZSA testnet.

### Added

- Issuer provenance: every asset carries its issuance validating key, and
  chain-level collections (assets grouped by issuer) are served at
  `GET /api/v1/collections`, browsable at `/issuers` in the console.
- Console: batch mint form (up to 16 assets, one transaction), inline
  "verify & register" form on unresolved asset pages, registry search
  (name / description / asset id / issuer), Issuers navigation.
- Background registry sync (`CACHET_SYNC_INTERVAL_SECS`, default 30s): the
  index tracks the chain tip continuously so no visitor pays for a cold
  catch-up scan.
- Page titles per route (asset pages resolve their display name
  server-side), Open Graph / Twitter cards with a generated social image,
  and a 404 page.

- Batch issuance: `POST /api/v1/assets/batch` mints up to 16 assets in one
  ZIP 227 issuance bundle — one transaction, one authorizing signature,
  all-or-nothing (proven on regtest: 3 assets, mixed finalization, 1 txid).
- Permissionless description resolution: `POST
/api/v1/assets/{id}/description` records an asset's plaintext description
  only if it hashes to the on-chain commitment (personalized BLAKE2b-256,
  ZIP 227). Open on read-only deployments — verification, not issuance.
- Every display name carries a `name_source` (`envelope` / `free_text`)
  and the console renders unverified free-text labels distinctly
  (anti-phishing display rule shared with ZIP 227 guidance).

- Mint studio: issue OrchardZSA assets with metadata sealed into the asset id
  (content-addressed bundle, SHA-256 committed in the on-chain description).
- Verifiable registry: public asset listing with names and images, plus
  in-browser re-verification of every bundle against its on-chain commitment.
- Public asset history: per-asset mints, burns and finalization with txids —
  transfers are shielded and never listed.
- Wallet panel: spendable balances of the tracked accounts, incremental
  trial-decryption sync with chain-reset detection.
- Read-only mode (`CACHET_READ_ONLY=1`) for public deployments: every
  mutating endpoint answers 403, browsing and verification stay open.
- Two networks: local OrchardZSA regtest (Docker) and the public ZSA testnet
  (`CACHET_NETWORK=zsa-testnet`).
- Postgres-backed registry index (derived data only, reconstructible from
  chain scans), OpenAPI-generated TypeScript client, Playwright e2e suite
  against a real regtest chain.

### Security

- Operator denylist (`cachet-server moderate …`): availability-only
  moderation of stored bundles and description texts, with reasons,
  timestamps and reversibility. Hidden bundles answer 410
  `hidden-by-operator`; the chain facts are untouched, honoring the rule
  that a registry can withhold but never lie.
- Read-only deployments no longer expose the operator's wallet:
  `GET /api/v1/wallet` answers 403 there and the console hides the panel —
  the operator's shielded balances are exactly the kind of information
  this project exists to keep private.

- Strict CORS (explicit origin, no wildcard), `X-Content-Type-Options:
nosniff` on the API, `Referrer-Policy: no-referrer` and frame denial on the
  console. No telemetry, no analytics, no IP logging (docs/PRIVACY.md).

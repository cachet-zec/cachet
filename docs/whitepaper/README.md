# Cachet working paper

[`cachet-whitepaper-v1.6.pdf`](cachet-whitepaper-v1.6.pdf) — also served
live at [cachetzec.com/cachet-whitepaper.pdf](https://cachetzec.com/cachet-whitepaper.pdf).

Editorial rule, same as the interface: **measured claims only**. Every
number in the paper comes from a benchmark run on the shipped binaries
or from the live deployment.

## Errata for v1.6

Corrections pending the next version of the paper. Where the paper and
this list disagree, this list is right.

- **"Activation on Zcash mainnet is not scheduled: the v6 format was
  deferred out of NU7."** Mainnet has had a v6 transaction format since
  NU6.3 (ZIP 229, Ironwood, July 2026), and NU7 (ZIP 259) activated in
  November 2026; neither carries ZSA. What is not on mainnet is the
  ZSA-carrying v6 that the withdrawn ZIP 230 specified, the one Cachet
  builds. ZIPs 226 and 227 name no network upgrade.
- **Roadmap: "ZSA activates on Zcash mainnet: Cachet retargets by
  configuration."** Not so. Since NU6.3 the Orchard pool is sealed, so
  OrchardZSA, which extends Orchard, has no mainnet pool to deploy into
  as specified: ZSA has to be carried over to the Ironwood pool (or a
  successor), in a transaction format that can hold it. A mainnet
  Cachet means rebuilding against that stack (SECURITY.md).
- **"This is the anti-phishing display rule ZIP 227 asks wallets to
  adopt."** ZIP 227 asks wallets not to display a description alone as
  an asset's name. Provenance (sealed or free text) says whether a name
  is bound to the asset id, not who issued it: two issuers can seal the
  same name. The console now shows the issuer key with every name and
  warns when several assets carry the same one.
- **"Asset Digest."** ZIP 227 now calls the 64-byte value the Asset UUID;
  "ZSA-Asset-Digest" is its BLAKE2b personalization. The paper's "asset
  id" is the encoding of ZIP 227's Asset Base; ZIP 227's Asset
  Identifier is the pair (issuer key, description hash).

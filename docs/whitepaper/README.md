# Cachet working paper

[`cachet-whitepaper-v1.7.pdf`](cachet-whitepaper-v1.7.pdf) — also served
live at [cachetzec.com/cachet-whitepaper.pdf](https://cachetzec.com/cachet-whitepaper.pdf).

Editorial rule, same as the interface: **measured claims only**. Every
number in the paper comes from a benchmark run on the shipped binaries
or from the live deployment, on the date it gives.

## Source and build

The paper is generated from [`paper.md`](paper.md) by
[`build.py`](build.py) (ReportLab), which writes the versioned PDF here
and the copy the console serves (`console/public/cachet-whitepaper.pdf`),
byte for byte the same:

```bash
python3 docs/whitepaper/build.py            # needs python3-reportlab
```

The text is set in Georgia with Consolas labels when a folder holding
those fonts is given (`--fonts`, or `CACHET_PAPER_FONTS`; the Windows
fonts folder has them), and in DejaVu Serif with DM Mono otherwise; the
cover's title is the console's Bodoni Moda. The PDF is deterministic for
a given source and set of fonts. Change the text in `paper.md`, bump
`version` in its front matter, rebuild, and commit the source and both
PDFs together.

## Changes in v1.7

Version 1.7 corrects what v1.6 said about mainnet, about ZIP 227's display
rule and about ZIP 227's names, and describes the deployment of 1 December
2026:

- **Mainnet.** v1.6 said the v6 format "was deferred out of NU7". Mainnet
  has had a v6 transaction format since NU6.3 (ZIP 229, Ironwood, July
  2026), and NU7 (ZIP 259) activated in November 2026; neither carries
  ZSA. What is not on mainnet is the ZSA-carrying v6 that the withdrawn
  ZIP 230 specified, the one Cachet builds.
- **Roadmap.** v1.6 said Cachet "retargets by configuration" when ZSA
  activates on mainnet. Since NU6.3 the Orchard pool is sealed, so ZSA has
  to be carried over to the Ironwood pool (or a successor) first, and
  Cachet rebuilt against that stack (SECURITY.md).
- **Names.** v1.6 called the sealed/free-text provenance "the anti-phishing
  display rule ZIP 227 asks wallets to adopt". Provenance binds a name to
  an asset id, not to an issuer; the console now shows the issuer key with
  every name and flags names several assets carry.
- **Terms.** The 64-byte value is ZIP 227's Asset UUID (earlier drafts:
  Asset Digest); Cachet's asset id is the encoding of the Asset Base.
- **Figures.** The registry count, the issuer concentration and the
  limits of the public instance are as of 1 December 2026. The proving
  measurements are still those of 0.5.0, and say so.

#!/usr/bin/env python3
"""Mirror a Cachet registry, re-hashing every byte it serves.

This script downloads a registry's signed snapshot and every metadata
bundle it references, and re-derives each hash locally: a modified bundle
fails its hash and is refused, a tampered snapshot fails its digest.

What it checks, and what it does not:

- The snapshot's signature, against the operator key you pin with
  `--expect-key` (the key for cachetzec.com is built in). A key taken
  from the same response it signs would prove nothing: a hostile server
  signs with its own.
- Every bundle, against the SHA-256 inside the asset description that
  references it.
- Not the descriptions themselves: each one derives its asset id under
  ZIP 227 (a Pallas hash-to-curve this standard-library script does not
  implement). The snapshot vouches for them under the operator's key; the
  console's asset page and the verify engine check them against the chain.

    python scripts/mirror.py                       # mirror cachetzec.com
    python scripts/mirror.py --api https://your.instance --out ./mirror
    python scripts/mirror.py --ipfs                # ...then pin to a local IPFS node

Bundle IPFS addresses (derived from the hashes) go to `cids.json`; `--ipfs`
also pins each verified bundle to your own node as a single block.

Standard library only. If the `cryptography` package happens to be
installed, the snapshot's Ed25519 signature is verified too; without it
the script still verifies every digest and says plainly what it skipped.

Exit code 0 means: everything downloaded was verified. Any hash mismatch
exits non-zero -- that is the interesting failure, and it should be loud.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

DEFAULT_API = "https://api.cachetzec.com"
# The public instance's snapshot key, as published out of band (README,
# this repository). Any other instance: pass its operator's key with
# --expect-key, from somewhere other than the instance itself.
KNOWN_KEYS = {
    DEFAULT_API: "675252079a5bed76ccc48fb65c7dddb0cf7d072e4fed609fcafcf40be4e0e13f",
}
# The registry serves public data; pace requests so a mirror never looks
# like a flood to the instance's rate limiter.
REQUEST_PAUSE_SECONDS = 0.1
SNAPSHOT_DOMAIN = b"cachet-snapshot-v1"


# CIDv1, codec raw (0x55), multihash sha2-256 (0x12), 32 bytes (0x20).
CID_RAW_SHA256_PREFIX = bytes([0x01, 0x55, 0x12, 0x20])


class MirrorError(RuntimeError):
    pass

# Everything below talks to a server this script does not trust. Reads are
# capped, redirects are refused (a hostile registry could otherwise steer
# requests at another host), and what it says is printed with control
# characters removed.
MAX_RESPONSE_BYTES = 64 * 1024 * 1024


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: D102
        raise urllib.error.HTTPError(req.full_url, code, "redirect refused", headers, fp)


_OPENER = urllib.request.build_opener(_NoRedirect)


def read_capped(response, limit: int = MAX_RESPONSE_BYTES) -> bytes:
    data = response.read(limit + 1)
    if len(data) > limit:
        raise ValueError(f"response larger than {limit} bytes")
    return data


def printable(value: object, limit: int = 200) -> str:
    return "".join(c if c.isprintable() else "?" for c in str(value))[:limit]


def bundle_cid(sha256_hex: str) -> str:
    """The IPFS address of a bundle stored as one raw block."""
    body = CID_RAW_SHA256_PREFIX + bytes.fromhex(sha256_hex)
    return "b" + base64.b32encode(body).decode("ascii").lower().rstrip("=")


def pin_to_ipfs(path: Path, expected_cid: str) -> None:
    """Pin one bundle as a single raw block (`ipfs add` would chunk it) and
    check the node answers with the derived address."""
    try:
        result = subprocess.run(
            ["ipfs", "block", "put", "--cid-codec=raw", "--mhtype=sha2-256", "--pin=true", str(path)],
            capture_output=True,
            text=True,
            timeout=120,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise MirrorError(f"ipfs block put failed: {error}") from error
    if result.returncode != 0:
        raise MirrorError(f"ipfs block put failed: {result.stderr.strip() or result.stdout.strip()}")
    answered = result.stdout.strip().split()[-1] if result.stdout.strip() else ""
    if answered != expected_cid:
        raise MirrorError(f"IPFS node answered {answered!r}, expected {expected_cid}")


def fetch(api: str, path: str, timeout: int = 30) -> bytes:
    try:
        with _OPENER.open(api.rstrip("/") + path, timeout=timeout) as response:
            return read_capped(response)
    except urllib.error.HTTPError as error:
        raise MirrorError(f"{path}: HTTP {error.code}") from error
    except Exception as error:  # network, TLS, timeout
        raise MirrorError(f"{path}: {error}") from error


def verify_signature(snapshot: dict, expected_key: str | None) -> str:
    """Check the operator's Ed25519 signature when we can, and say so."""
    served_key = str(snapshot.get("public_key", "")).lower()
    if expected_key is not None and served_key != expected_key.lower():
        raise MirrorError(
            f"snapshot signed by key {printable(served_key, 16)}..., "
            f"expected {expected_key[:16]}... -- refusing to mirror"
        )
    try:
        from cryptography.exceptions import InvalidSignature
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    except ImportError:
        return "skipped (pip install cryptography to verify it)"
    try:
        key = Ed25519PublicKey.from_public_bytes(bytes.fromhex(snapshot["public_key"]))
        # The operator signs the domain string followed by the payload digest,
        # never the payload itself: domain separation keeps this signature
        # from ever being replayed as a signature over something else.
        key.verify(
            bytes.fromhex(snapshot["signature"]),
            SNAPSHOT_DOMAIN + bytes.fromhex(snapshot["sha256"]),
        )
        if expected_key is None:
            return "valid, but under a key this script was not told to expect (--expect-key)"
        return "VALID (pinned key)"
    except InvalidSignature:
        raise MirrorError("snapshot signature is INVALID -- refusing to mirror")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--api", default=DEFAULT_API, help=f"registry API (default {DEFAULT_API})")
    parser.add_argument("--out", default="mirror", help="output directory (default ./mirror)")
    parser.add_argument("--limit", type=int, default=0, help="stop after N bundles (0 = all)")
    parser.add_argument(
        "--expect-key",
        default=None,
        help="the operator's Ed25519 snapshot key (hex), obtained out of band; "
        "built in for the default API",
    )
    parser.add_argument(
        "--ipfs",
        action="store_true",
        help="pin every verified bundle to the local IPFS node (needs the `ipfs` CLI)",
    )
    args = parser.parse_args()
    expected_key = args.expect_key or KNOWN_KEYS.get(args.api.rstrip("/"))
    if expected_key is not None and (
        len(expected_key) != 64 or any(c not in "0123456789abcdefABCDEF" for c in expected_key)
    ):
        raise MirrorError("--expect-key must be 64 hex characters")

    if args.ipfs and shutil.which("ipfs") is None:
        raise MirrorError("--ipfs needs the `ipfs` command (Kubo) on PATH, with a node initialised")

    out = Path(args.out)
    bundles_dir = out / "bundles"
    bundles_dir.mkdir(parents=True, exist_ok=True)

    print(f"mirroring {args.api}")

    # 1. The signed snapshot: the registry's own claim about its contents.
    snapshot = json.loads(fetch(args.api, "/api/v1/snapshot"))
    payload_bytes = base64.b64decode(snapshot["payload"])

    digest = hashlib.sha256(payload_bytes).hexdigest()
    if digest != snapshot["sha256"]:
        raise MirrorError(
            f"snapshot digest mismatch: served {snapshot['sha256']}, computed {digest}"
        )
    signature_state = verify_signature(snapshot, expected_key)

    payload = json.loads(payload_bytes)
    (out / "snapshot.json").write_bytes(json.dumps(snapshot, indent=2).encode())
    (out / "payload.json").write_bytes(payload_bytes)

    print(f"  snapshot   {len(payload['assets'])} assets at tip {printable(payload['tip_height'])}")
    print(f"  digest     VERIFIED ({digest[:16]}...)")
    print(f"  signature  {signature_state}  key {printable(snapshot['public_key'], 16)}...")

    # 2. Every bundle the snapshot commits to, verified against the hash
    #    inside the asset description that references it. (The description
    #    derives the asset id under ZIP 227; this script does not recompute
    #    that, see the module docstring.)
    wanted: dict[str, str] = {}
    for asset in payload["assets"]:
        description = asset.get("description") or ""
        if not description.startswith('{"v":1'):
            continue  # no Cachet envelope: nothing content-addressed to fetch
        try:
            sha256 = json.loads(description)["sha256"]
        except (ValueError, KeyError, TypeError):
            continue
        # Untrusted, and it ends up in a file name: real SHA-256 hex only.
        if not isinstance(sha256, str) or len(sha256) != 64 or any(c not in "0123456789abcdef" for c in sha256):
            continue
        wanted.setdefault(sha256, asset["asset_id"])

    if args.limit:
        wanted = dict(list(wanted.items())[: args.limit])

    print(f"\n  {len(wanted)} bundles referenced by an envelope")
    verified = cached = withheld = unavailable = 0
    failures: list[str] = []

    for sha256, asset_id in wanted.items():
        target = bundles_dir / f"{sha256}.json"
        if target.exists() and hashlib.sha256(target.read_bytes()).hexdigest() == sha256:
            cached += 1
            continue
        try:
            raw = fetch(args.api, f"/api/v1/metadata/{sha256}")
        except MirrorError as error:
            # 410 is an operator withholding this bundle: legitimate, and
            # distinct from it being missing. Either way the mirror goes on.
            if "HTTP 410" in str(error):
                withheld += 1
            else:
                unavailable += 1
            continue
        computed = hashlib.sha256(raw).hexdigest()
        if computed != sha256:
            failures.append(f"{sha256} (asset {asset_id}): served bytes hash to {computed}")
            continue
        target.write_bytes(raw)
        verified += 1
        time.sleep(REQUEST_PAUSE_SECONDS)

    print(f"  verified   {verified} newly downloaded, {cached} already held")
    if withheld:
        print(f"  withheld   {withheld} (operator moderation -- the chain record is untouched)")
    if unavailable:
        print(f"  missing    {unavailable} (not served by this instance)")

    if failures:
        print("\nHASH MISMATCH -- this registry served bytes that do not match their descriptions:")
        for failure in failures:
            print(f"  {failure}")
        return 1

    # 3. IPFS addresses of everything held, derived from the hashes alone.
    held = sorted(sha for sha in wanted if (bundles_dir / f"{sha}.json").exists())
    cids = {sha: bundle_cid(sha) for sha in held}
    (out / "cids.json").write_bytes(json.dumps(cids, indent=2).encode())
    print(f"  ipfs       {len(cids)} addresses written to cids.json")

    if args.ipfs:
        for sha, cid in cids.items():
            pin_to_ipfs(bundles_dir / f"{sha}.json", cid)
        print(f"  pinned     {len(cids)} bundles on the local IPFS node, addresses confirmed")

    print(f"\nmirror complete in {out.resolve()}")
    print("every bundle re-hashed locally against its description; the descriptions are")
    print("the ones the snapshot signs (check them against the chain with the verify engine).")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except MirrorError as error:
        print(f"error: {error}", file=sys.stderr)
        sys.exit(2)
    except KeyboardInterrupt:
        sys.exit(130)

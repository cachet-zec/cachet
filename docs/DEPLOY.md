# Deploying the public read-only instance

The public instance at [cachetzec.com](https://cachetzec.com) runs on a
small VPS (Njalla, Debian 13) as four containers behind Caddy:

```
caddy (TLS, :80/:443) ── cachetzec.com      → console (Next.js, :3000)
                      └─ api.cachetzec.com  → server  (cachet-server, :8080)
server ── postgres (internal only)
```

Design decisions:

- **Read-only** (`CACHET_READ_ONLY=1`): minting, transfers, burns and the
  wallet endpoint answer 403. Description resolution stays open — it is
  verification, not issuance — and so does metadata upload: community
  mints seal full bundles (name, description, image). The storage bound
  is chain-anchored — a garbage collector sweeps bundles that no
  resolved asset description references after a 30-minute grace, a
  per-client upload budget (60/min), a per-client relay budget (10/min)
  and cap of 8 relays in flight, a 256 KB ceiling per sealed image and
  an orphan-pool cap bound the transient window, and a daily
  systemd timer on the host backs up the three tables not derivable
  from the chain.
- **Optional operator surfaces, off by default.** `CACHET_ADMIN_TOKEN`
  enables the token-gated moderation API and the console's `/admin` page
  (404 everywhere without it; a token under 32 characters is refused),
  including the pause switch that stops and resumes minting through the
  instance during a spam wave (the instance also pauses itself under a
  relay flood and reopens on its own; the webhook below is told);
  `CACHET_DISCORD_WEBHOOK` posts relayed mints — asset ids and txid, never
  a client address — to a Discord webhook, and one line each time the node
  has been unreachable for five minutes, comes back, or the chain resets.
  Both live in `.env.prod`; see
  `infra/prod/.env.prod.example`.
- **A throwaway seed.** The server requires a seed to boot, but this
  instance never signs anything: it gets a seed generated for it alone.
  The real issuer seed never touches the machine, so a compromised server
  holds nothing worth stealing.
- **The VPS never compiles.** Images are built locally (the QEDIT
  toolchain needs more RAM than the box has) and shipped with
  `docker save | ssh docker load`. The box only runs them.
- **Postgres is derived data, minus three tables** (ADR-001/P4).
  Losing the volume costs a ~1 minute resync for everything the chain can
  rebuild. What it cannot rebuild: `metadata_bundles` (community
  descriptions and images), `asset_descriptions` (the resolution
  journal) and `moderation_hidden` (operator judgment). That is exactly
  what the daily timer above backs up.

## One-time setup

1. VPS with an SSH key, Debian 13. DNS at the registrar:
   `A @ → <ip>`, `A api → <ip>` (`www` optional; Caddy redirects it).
2. Install Docker on the box:
   `ssh root@<ip> 'bash -s' < infra/prod/server-setup.sh`
3. Create `infra/prod/.env.prod` from `.env.prod.example`. All three
   values are mandatory — the server aborts at startup without them:
   a random `POSTGRES_PASSWORD`, a throwaway `CACHET_SEED_PHRASE` from
   `cachet-server --generate-seed`, and a `CACHET_SNAPSHOT_KEY` from
   `cachet-server --generate-snapshot-key`.

## Deploy (and redeploy)

This build proves for the fixed Orchard circuit (halo2_gadgets 0.5). It
must talk to a node of QEDIT's `zsa1` line (Zebra 5.2.0 or later): the
default for `CACHET_NETWORK=zsa-testnet` is `https://rpc.test-zsa.org`,
and `CACHET_NODE_URL` overrides it. The older node at
`dev.zebra.zsa-test.net` verifies with the old circuit and rejects every
proof from this build. That test network is ephemeral by its operator's
own description: a reset takes every asset and balance with it, the
registry's journal and bundles stay, and `/continuity` lists them.

```bash
bash infra/prod/deploy.sh root@<ip>
# or, to stop retyping it:
export CACHET_DEPLOY_HOST=root@<ip>
bash infra/prod/deploy.sh
```

The target is never baked into the script — this is the same file every
self-hoster runs, and it should point at nobody's box by default. The
two values that cannot come from `.env.prod` are the console's own origin
and its API origin: Next inlines both into the JS bundle at build time, so
they are build args with defaults. The site origin is what `robots.txt`,
`sitemap.xml` and the social-card metadata advertise, so a fork that leaves
it alone would point crawlers at cachetzec.com. Self-hosters override both:

```bash
CACHET_SITE_URL=https://example.org CACHET_API_URL=https://api.example.org \
  bash infra/prod/deploy.sh root@<ip>
```

Builds both images, ships them, uploads the compose file + Caddyfile +
env, restarts the stack, prunes old layers. Zero-ish downtime; Caddy
keeps its certificates in a volume across restarts.

## Operations

```bash
# status / logs
# (--env-file on every call: without it compose warns that the secrets are
# unset, which is about its own parsing, not the running stack)
ssh root@<ip> 'cd /opt/cachet && docker compose -f docker-compose.prod.yml --env-file .env.prod ps'
ssh root@<ip> 'cd /opt/cachet && docker compose -f docker-compose.prod.yml --env-file .env.prod logs -f server'

# operator moderation (availability-only denylist, see packages/registry-spec)
ssh root@<ip> 'cd /opt/cachet && docker compose -f docker-compose.prod.yml --env-file .env.prod \
  exec server cachet-server moderate list'

# one-screen health: load, memory against the ceilings, containers, API errors
bash infra/prod/status.sh root@<ip>

# copy the newest bundle-store dump off the host (default: ~/cachet-backups)
bash infra/prod/pull-backup.sh root@<ip>
```

Backups: `server-setup.sh` installs a systemd timer that dumps, once a
day, the three tables the chain cannot rebuild (metadata bundles,
resolved descriptions, moderation), plus the persisted mint pause and
the record of filled swap offers, into `/opt/cachet/backups`, keeping
the seven newest good dumps. A dump that lacks any of those tables (a
`pg_dump` that failed mid-pipe) is discarded, the unit fails
(`systemctl --failed` shows it) and the older dumps stay; `pull-backup.sh`
also refuses a dump without the bundle table. Re-run `server-setup.sh`
(idempotent) on an existing host to install this version of the job.
They live on the same disk as the database, so
`pull-backup.sh` is the copy that survives the machine: run it from a
laptop or a scheduled task. Everything else the registry holds is
recomputed from the chain at boot.

The server's background sync keeps the index at the chain tip every 30s;
after a fresh boot the first full index build takes about a minute.

Going back a version: the server applies its database migrations when it
starts, and refuses to start on a database carrying a migration it does
not know. Before redeploying an older version, pull a backup, then remove
what the newer one added. For 0.5.0 that is migrations 9, 10 and 11:
derived columns and indexes only. The search columns and the ranks are
recomputed at start, the image flag when a bundle is stored, the issuer
column is refilled from the chain for every asset still on it. The
`pg_trgm` extension can stay: nothing older uses it.

```sql
DROP INDEX IF EXISTS assets_by_ord, assets_by_issuer, assets_by_name_rank,
                     asset_descriptions_search;
ALTER TABLE asset_descriptions
  DROP COLUMN IF EXISTS search_text,
  DROP COLUMN IF EXISTS name_rank,
  DROP COLUMN IF EXISTS issuer_ik;
ALTER TABLE assets DROP COLUMN IF EXISTS name_rank;
ALTER TABLE metadata_bundles DROP COLUMN IF EXISTS has_image;
DELETE FROM _sqlx_migrations WHERE version IN (9, 10, 11);
```

Going back from 0.6.0 to 0.5.0 removes migrations 12 and 13: the swap
board's table, whose open offers are lost (a maker posts again), and the
activity column, recomputed from the events by migration 13 when it is
applied again.

```sql
DROP TABLE IF EXISTS swap_offers;
DROP INDEX IF EXISTS assets_by_activity;
ALTER TABLE assets DROP COLUMN IF EXISTS last_height;
DELETE FROM _sqlx_migrations WHERE version IN (12, 13);
```

Going back to 0.6.0 from a version with migration 14 drops the record of
which transaction filled which board offer (transaction pages stop naming
the offer; the swaps themselves are on chain and untouched):

```sql
DROP TABLE IF EXISTS swap_fills;
DROP INDEX IF EXISTS swap_offers_txid;
ALTER TABLE swap_offers DROP COLUMN IF EXISTS txid;
DELETE FROM _sqlx_migrations WHERE version = 14;
```

Going back from a version with migration 15 narrows the amount columns to
`BIGINT` again. It works while every stored amount fits one and fails
with `bigint out of range` otherwise; the older version could not index
such a chain anyway:

```sql
ALTER TABLE assets
  ALTER COLUMN issued TYPE BIGINT,
  ALTER COLUMN burned TYPE BIGINT;
ALTER TABLE asset_events ALTER COLUMN amount TYPE BIGINT;
DELETE FROM _sqlx_migrations WHERE version = 15;
```

## After a deploy

- `python scripts/verify-site.py --site https://your.site` checks that the
  site serves the mint worker and wasm engines this checkout commits.
- Optional knobs, all read from `.env.prod` by `deploy.sh` and baked into the
  console at build time: `CACHET_REGISTRIES` (other registries the console
  can read; listing one means trusting its operator), `CACHET_EXPLORER_BLOCK_URL`
  and `CACHET_EXPLORER_TX_URL` (block explorer URL templates). Server side,
  `CACHET_CORS_ORIGIN` takes a comma-separated list of origins.
- `python scripts/mirror.py` then `python scripts/restore.py --to <api>` moves
  the sealed content of one instance to another through the public routes.

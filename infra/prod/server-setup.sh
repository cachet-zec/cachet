#!/usr/bin/env bash
# One-time VPS preparation (Debian 13). Run as root ON THE SERVER, or via:
#   ssh user@host 'bash -s' < infra/prod/server-setup.sh
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
apt-get update
# docker.io ships Docker Engine on Debian; the compose v2 CLI plugin is
# packaged as docker-compose (trixie) — try the known names in order.
apt-get install -y docker.io
apt-get install -y docker-compose-v2 2>/dev/null \
  || apt-get install -y docker-compose 2>/dev/null \
  || apt-get install -y docker-compose-plugin

# Security updates install themselves. The box runs one service from
# prebuilt images, so an unattended patch cycle is strictly safer than a
# human remembering to log in. No automatic reboot: a kernel update waits
# for an operator, and a deploy restarts the stack anyway.
apt-get install -y unattended-upgrades
cat > /etc/apt/apt.conf.d/20auto-upgrades <<'AUTO'
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
AUTO
systemctl enable --now unattended-upgrades 2>/dev/null || true

systemctl enable --now docker
mkdir -p /opt/cachet

# Daily backup of the THREE tables not derivable from the chain: the
# content-addressed bundles (the chain holds only their hashes, so
# community images and descriptions live here), the description
# resolution journal, and the operator's moderation list; plus two small
# operator tables nothing else can rebuild either (the persisted mint
# pause, and which transaction filled which swap offer). Local rotating
# dumps, 7 kept; idempotent install.
mkdir -p /opt/cachet/backups
chmod 700 /opt/cachet/backups
cat > /etc/cron.daily/cachet-bundles-backup <<'CRON'
#!/usr/bin/env bash
# Dump the bundle store from the compose Postgres; keep the last 7 good
# dumps. A dump is kept only once it is known to hold every table: a
# pg_dump failing inside a pipe used to leave a small, valid, EMPTY .gz,
# and the rotation then deleted the good ones. Any failure exits non-zero,
# so the systemd unit shows as failed (systemctl --failed) and the last
# good dumps stay.
set -euo pipefail
umask 077
cd /opt/cachet
tables="metadata_bundles asset_descriptions moderation_hidden operator_settings swap_fills"
day=$(date +%Y%m%d)
part="backups/bundles-$day.sql.gz.part"
trap 'rm -f "$part"' EXIT
args=()
for table in $tables; do args+=(--table="$table"); done
docker compose -f docker-compose.prod.yml --env-file .env.prod exec -T postgres \
  pg_dump -U cachet -d cachet "${args[@]}" | gzip > "$part"
# pg_dump writes a COPY block for every table it dumped, empty ones
# included. grep -o reads the whole stream, so pipefail sees no SIGPIPE.
dumped=$(zcat "$part" | grep -o '^COPY public\.[a-z_]* ' || true)
for table in $tables; do
  case "$dumped" in
    *"COPY public.$table "*) ;;
    *) echo "cachet backup: table $table missing from the dump, keeping the old ones" >&2; exit 1 ;;
  esac
done
mv "$part" "backups/bundles-$day.sql.gz"
trap - EXIT
ls -1t backups/bundles-*.sql.gz | tail -n +8 | xargs -r rm --
CRON
chmod 755 /etc/cron.daily/cachet-bundles-backup
# A minimal Debian ships no cron daemon, so /etc/cron.daily alone runs
# nothing (this bit a real deployment: the backup silently never ran).
# Drive the script from a systemd timer, which every Debian has.
cat > /etc/systemd/system/cachet-bundles-backup.service <<'UNIT'
[Unit]
Description=Cachet: dump the three tables the chain cannot rebuild
After=docker.service

[Service]
Type=oneshot
ExecStart=/etc/cron.daily/cachet-bundles-backup
UNIT
cat > /etc/systemd/system/cachet-bundles-backup.timer <<'UNIT'
[Unit]
Description=Cachet: daily bundle-store backup

[Timer]
OnCalendar=daily
RandomizedDelaySec=15m
Persistent=true

[Install]
WantedBy=timers.target
UNIT
systemctl daemon-reload
systemctl enable --now cachet-bundles-backup.timer

echo "--- versions:"
docker --version
docker compose version
echo "--- ready: /opt/cachet"

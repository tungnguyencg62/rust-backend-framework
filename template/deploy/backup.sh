#!/usr/bin/env bash
# Backs up both databases of the production stack: "app" (the application)
# and "postgres" (GoTrue: users, sessions). Keeps the newest KEEP backups.
#
#   bash deploy/backup.sh                 # from the project directory
#   KEEP=30 BACKUP_DIR=/var/backups/shop bash deploy/backup.sh
#
# Cron, every day at 03:00 (crontab -e):
#   0 3 * * * cd /opt/shop-api && bash deploy/backup.sh >> backups/backup.log 2>&1
#
# Restore: docs/deploy.md, "Sao lưu và khôi phục".
set -euo pipefail
cd "$(dirname "$0")/.."

dir=${BACKUP_DIR:-backups}
keep=${KEEP:-14}
stamp=$(date -u +%Y%m%dT%H%M%SZ)
compose=(docker compose -f deploy/docker-compose.yml)

mkdir -p "$dir"
chmod 700 "$dir"
for db in app postgres; do
    file="$dir/$db-$stamp.dump"
    # Custom format: compressed, restorable table by table with pg_restore.
    "${compose[@]}" exec -T db pg_dump -U postgres --format=custom "$db" > "$file.tmp"
    mv "$file.tmp" "$file"
    echo "$(date -u +%FT%TZ) $file $(du -h "$file" | cut -f1)"
done

# Keep the newest $keep backups of each database.
for db in app postgres; do
    ls -1t "$dir/$db"-*.dump 2>/dev/null | tail -n +"$((keep + 1))" | xargs -r rm --
done

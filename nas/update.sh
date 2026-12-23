#!/bin/bash
# brings atlas and its programs up to date and removes the versions they replace, which docker would keep forever.
# touches nothing else on the nas. downloads pause for a minute and go on by themselves
set -euo pipefail
cd "$(dirname "$0")"
[ -f .env ] || { echo "run setup.sh first"; exit 1; }
# the newest settings and scripts, then this script again if it was one of them. a copy without git keeps the ones it has
if [ "${1:-}" != newest ] && git rev-parse --git-dir > /dev/null 2>&1; then
    git pull --quiet --ff-only
    exec ./update.sh newest
fi
# without a vpn login the downloads were never started, and they shouldn't be now
if [ -f vpn.env ]; then export COMPOSE_PROFILES=downloads; fi

# written down, so what one run couldn't finish the next one still clears away
docker compose images -q >> data/replaced
docker compose pull --quiet --ignore-buildable
docker compose build --quiet --pull atlas
if ! docker compose up -d --wait --wait-timeout 180; then
    echo "Not everything started. The old versions are kept. This shows which one it is: docker compose ps"
    exit 1
fi

# only what atlas itself ran until now. docker refuses to remove one that something else still uses
for image in $(comm -23 <(sort -u data/replaced) <(docker compose images -q | sort -u)); do
    docker image inspect "$image" > /dev/null 2>&1 || continue # docker took it away by itself
    docker image rm "$image" > /dev/null 2>&1 || echo "an old version stays, because something else uses it: ${image:0:12}"
done
rm data/replaced
# the pieces atlas was built from. they only make another build quicker
docker builder prune -f --filter until=1h > /dev/null
echo "Atlas is up to date."

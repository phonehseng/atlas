#!/bin/bash
# takes atlas off this machine: its containers and the images only it used. asks before it deletes any settings, and
# never touches films and shows
set -euo pipefail
cd "$(dirname "$0")"
# shellcheck source=parts.sh
. ./parts.sh
[ -f .env ] || { echo "Atlas isn't set up in this folder."; exit 1; }
media=$(setting MEDIA "")

echo "This stops Atlas and removes it from Docker. Your films and shows in $media stay."
agrees "Go on?" n || { echo "Nothing was changed."; exit 1; }
settings=stay
echo "The settings are your choices, what Atlas follows, the VPN login, and the accounts of a Jellyfin that came with it."
if agrees "Delete them too? They can't be brought back. If you keep them, ./install.sh goes on where you stopped." n; then
    settings=go
fi

running > data/before
docker compose --profile downloads --profile jellyfin down
if [ "$settings" = go ]; then
    # some of the programs write as root, so docker clears away what this person can't
    helper=$(awk '$1 == "sonarr" { print $3 }' data/before)
    cp data/before .images
    rm -rf data 2> /dev/null || {
        [ -z "$helper" ] || docker run --rm --network none -v "$PWD/data:/old" --entrypoint find "$helper" /old -mindepth 1 -delete
        rm -rf data
    }
    mkdir -p data
    mv .images data/before
    rm -f .env vpn.env
fi
while read -r image; do
    docker image rm "$image" > /dev/null 2>&1 || echo "This image stays, because something else uses it: $(grep -F "$image" data/before | cut -d' ' -f2)"
done < <(cut -d' ' -f3 data/before | sort -u)
rm data/before
[ "$settings" = stay ] || rmdir data

echo "Atlas is gone. Your films and shows are where they were."
echo "Beside them stay .atlas-downloads, .atlas-bin with what was deleted lately, and .atlas-backup with copies of the"
echo "settings and the programs' keys. Delete these three yourself if you don't need them."
if [ "$settings" = go ]; then echo "This folder can go as well."; else echo "Your settings are in $PWD."; fi

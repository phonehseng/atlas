#!/bin/bash
# brings atlas and its programs up to date and removes the versions they replace, which docker would keep forever.
# touches nothing else on the machine. downloads pause for a minute and go on by themselves. when something new doesn't
# start, the version from before comes back
#
#   ./update.sh                 the newest release, or the newest from git where atlas was installed with git
#   ./update.sh into FOLDER     puts this release over the atlas in FOLDER, which keeps its settings
set -euo pipefail
cd "$(dirname "$0")"
here=$(pwd -P)
# shellcheck source=parts.sh
. ./parts.sh
# where the releases are. another place is only for trying one out
releases=${ATLAS_RELEASES:-https://github.com/phonehseng/atlas/releases/latest/download}

new=""
if [ "${1:-}" = into ]; then
    new=$here
    cd "${2:?which folder is atlas in?}"
fi
[ -f .env ] || { echo "Atlas isn't set up here yet. Run install.sh first."; exit 1; }

# the newest settings and scripts from git, then this script again if it was one of them. a release has none
if [ -z "$new" ] && [ ! -f version ] && [ "${1:-}" != newest ] && git rev-parse --git-dir > /dev/null 2>&1; then
    git pull --quiet --ff-only
    exec ./update.sh newest
fi

fetch() {
    rm -rf data/new
    mkdir -p data/new
    local file=Atlas-linux.tar.gz one
    for one in "$file" "$file.sha256"; do
        curl -fsSL --retry 3 --proto '=https,file' --proto-redir '=https' -o "data/new/$one" "$releases/$one" || {
            echo "The newest Atlas can't be fetched. Nothing was changed."
            exit 1
        }
    done
    (cd data/new && sha256sum --check --status "$file.sha256") || {
        rm -rf data/new
        echo "The file that came isn't the one that was published. Nothing was changed. Try again later."
        exit 1
    }
    tar -xzf "data/new/$file" -C data/new --no-same-owner
    new=$PWD/data/new/atlas
    [ -f "$new/version" ] || { echo "The release isn't complete. Nothing was changed."; exit 1; }
}

# this script is replaced as well. the one that runs stays open until its end, so it knows how to go back
put_in_place() {
    local path name
    rm -rf data/previous
    mkdir -p data/previous
    : > data/added
    for path in "$new"/*; do
        name=${path##*/}
        [[ "$name" != data ]] || continue
        if [ -e "$name" ]; then mv "$name" data/previous/; else echo "$name" >> data/added; fi
        cp -a "$path" "$name"
    done
}

go_back() {
    local path name service image id
    if [ -d data/previous ]; then
        while read -r name; do rm -rf "./${name:?}"; done < data/added
        for path in data/previous/*; do
            rm -rf "./${path##*/}"
            mv "$path" .
        done
        rm -rf data/previous data/added
    fi
    # only the ones that don't work. the settings of the others may be in a newer form already
    while read -r service image id; do
        [[ " $1 " != *" $service "* ]] || docker tag "$id" "$image"
    done < data/before
}

[ -n "$new" ] || [ ! -f version ] || fetch
# without a vpn login the downloads were never started, and they shouldn't be now
if [ -f vpn.env ]; then add_downloads; fi
# written down, so what one run couldn't finish the next one still clears away
running > data/before
cut -d' ' -f3 data/before >> data/replaced
ill=$(unwell 0)

if [ -n "$new" ] && [ "$(cat version 2> /dev/null)" != "$(cat "$new/version")" ]; then
    echo "Atlas $(cat "$new/version") is new here."
    put_in_place
fi
rm -rf data/new

trouble="" tried=""
if [ -f version ]; then
    tried="atlas-server:$(< version)"
    load_atlas || trouble=atlas
else
    docker compose build --quiet --pull atlas || { echo "Atlas couldn't be built. The version from before goes on."; exit 1; }
fi
docker compose pull --quiet --ignore-buildable || echo "Not every program could be fetched. The others stay as they are."
if [ -z "$trouble" ]; then
    if start; then
        for service in $(unwell 180); do
            # a vpn that was down before is no reason to go back
            if needs_vpn "$service" && [[ " $ill" == *" $service "* ]]; then
                echo "$service still doesn't work, as before. ./login.sh sets up the VPN again."
            else
                trouble+="$service "
            fi
        done
    else
        trouble=$(cut -d' ' -f1 data/before | tr '\n' ' ')
    fi
fi

if [ -n "$trouble" ]; then
    echo "This didn't start after the update: $trouble"
    echo "Going back to the version from before."
    running | cut -d' ' -f3 >> data/replaced || true # none can be asked when the new file for docker is broken
    go_back "$trouble"
    if start && [ -z "$(for service in $(unwell 180); do needs_vpn "$service" || echo "$service"; done)" ]; then
        echo "Everything runs as before. The update can be tried again later."
    else
        echo "Not everything runs. This shows which one it is: docker compose ps"
    fi
    if [ -n "$tried" ] && [ "$tried" != "atlas-server:$(cat version 2> /dev/null)" ]; then
        docker image rm "$tried" > /dev/null 2>&1 || true # it may not have come that far
    fi
    exit 1
fi

# only what atlas itself ran until now. docker refuses to remove one that something else still uses
for image in $(comm -23 <(sed 's/^sha256://' data/replaced | sort -u) <(running | sed 's/.* sha256://' | sort -u)); do
    docker image inspect "$image" > /dev/null 2>&1 || continue # docker took it away by itself
    docker image rm "$image" > /dev/null 2>&1 || echo "an old version stays, because something else uses it: ${image:0:12}"
done
rm -rf data/replaced data/before data/previous data/added
# the pieces atlas was built from. they only make another build quicker
[ -f version ] || docker builder prune -f --filter until=1h > /dev/null
echo "Atlas is up to date."

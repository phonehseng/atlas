#!/bin/bash
# tries the release for linux the way somebody at home uses it: a first install with a new jellyfin, installing again,
# updates that work and updates that don't, and removing it. everything it makes has a name of its own and goes at the end
#
#   test/linux-release.sh dist/Atlas-linux.tar.gz
#   LATER=yes test/linux-release.sh ...     leaves it running, for a look at it
set -euo pipefail
file=$(realpath "$1")
name=atlas-release-test
work=$(mktemp -d "$HOME/$name.XXXXXX")
# with a space, as people have them
media="$work/my media"
person=tester
# only for this jellyfin, which is gone in a few minutes
password=$(head -c 18 /dev/urandom | base64 | tr -d '/+=')

say() { printf '\n--- %s\n' "$*"; }
fail() { echo "FAILED: $*"; exit 1; }
setting() { sed -n "s/^$1='\(.*\)'$/\1/p" "$work/atlas/.env"; }

clean() {
    local status=$?
    if [ -n "${LATER:-}" ]; then echo "It stays in $work"; exit "$status"; fi
    if [ "$status" != 0 ] && [ -f "$work/atlas/.env" ]; then
        (cd "$work/atlas" && docker compose ps -a && docker compose logs --tail 30 atlas jellyfin) || true
    fi
    [ ! -f "$work/atlas/.env" ] || printf 'y\ny\n' | "$work/atlas/uninstall.sh" > /dev/null || true
    # some of the programs write as root
    rm -rf "$work" 2> /dev/null || sudo -n rm -rf "$work" || echo "This is left: $work"
    exit "$status"
}
trap clean EXIT

# a release as github has it, in a folder. what comes after its name is done to it first
release() { # folder, version, program (empty for the one that works)
    local to="$work/$1"
    mkdir -p "$to"
    tar -xzf "$file" -C "$to"
    local old
    old=$(< "$to/atlas/version")
    echo "$2" > "$to/atlas/version"
    sed -i "s/atlas-server:$old/atlas-server:$2/" "$to/atlas/compose.yaml"
    if [ -n "${3:-}" ]; then
        for one in "$to"/atlas/program/*/atlas-server; do echo "$3" > "$one"; done
    fi
    tar -C "$to" -czf "$to/Atlas-linux.tar.gz" atlas
    (cd "$to" && sha256sum Atlas-linux.tar.gz > Atlas-linux.tar.gz.sha256)
}

update() { # folder of the release
    ATLAS_RELEASES="file://$work/$1" ./update.sh
}

containers() { docker ps -q --no-trunc --filter "label=com.docker.compose.project=$name" | sort; }

works() {
    local port jellyfin token
    port=$(setting ATLAS_PORT)
    port=${port:-8700}
    jellyfin="http://127.0.0.1:$(setting JELLYFIN_PORT)"
    [[ "$(curl -fsS "http://127.0.0.1:$port/")" == *"<title>Atlas</title>"* ]] || fail "the page doesn't answer"
    # the name and the password go in by a file, which no list of programs shows
    token=$(printf '{"Username":"%s","Pw":"%s"}' "$person" "$password" | curl -fsS --data @- -H 'Content-Type: application/json' \
        -H 'Authorization: MediaBrowser Client="test", Device="test", DeviceId="test", Version="1"' \
        "$jellyfin/Users/AuthenticateByName" | python3 -c 'import json, sys; print(json.load(sys.stdin)["AccessToken"])')
    [[ "$(curl -fsS -H "X-Atlas-Token: $token" "http://127.0.0.1:$port/api/getting")" == *'"decides":true'* ]] ||
        fail "the administrator can't decide in atlas"
    [ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/api/getting")" = 401 ] || fail "a stranger gets in"
    curl -fsS -H "Authorization: MediaBrowser Token=\"$token\"" "$jellyfin/Library/VirtualFolders" |
        python3 -c 'import json, sys; assert sorted(one["Name"] for one in json.load(sys.stdin)) == ["Anime", "Movies", "Shows"]'
    echo "ok: the page, signing in, and jellyfin's libraries"
}

say "a first install"
mkdir "$media"
tar -xzf "$file" -C "$work"
cd "$work/atlas"
# if this machine has a jellyfin, it isn't used
others=$(curl -fsS -m 5 http://127.0.0.1:8096/System/Info/Public 2> /dev/null | grep -c Jellyfin) || true
{ [ "${others:-0}" = 0 ] && printf 'y\n1\n' || printf 'y\nn\n1\n'; printf '%s\n%s\nn\n' "$person" "$password"; } > "$work/typed"
COMPOSE_PROJECT_NAME=$name ./install.sh "$media" < "$work/typed"
rm "$work/typed"
works
[ -d "$media/Movies" ] && [ -d "$media/TVShows" ] && [ -d "$media/Anime" ] || fail "folders are missing"
! grep -rqF "$password" .env data/*.log 2> /dev/null || fail "the password was written down"
open=$(docker ps --filter "label=com.docker.compose.project=$name" --format '{{.Label "com.docker.compose.service"}} {{.Ports}}' | grep -E '0\.0\.0\.0|\[::\]' | cut -d' ' -f1 | sort | xargs)
[ "$open" = "atlas jellyfin" ] || fail "open to the network: $open"

say "installing again changes nothing"
before=$(containers) settings=$(< .env)
printf 'n\n' | ./install.sh
[ "$before" = "$(containers)" ] && [ "$settings" = "$(< .env)" ] || fail "it changed something"

old=$(< version)
say "a file that isn't the published one"
release false 9.0.0-false
echo more >> "$work/false/Atlas-linux.tar.gz"
! update false || fail "it was taken"
[ "$old" = "$(< version)" ] || fail "it was put in place"

say "an update that doesn't start"
release broken 9.0.1-broken "not a program"
! update broken || fail "it says that it works"
[ "$old" = "$(< version)" ] && [ "$settings" = "$(< .env)" ] || fail "the old version isn't back"
works

say "an update that docker can't read"
release torn 9.0.2-torn
echo "  : [" >> "$work/torn/atlas/compose.yaml"
tar -C "$work/torn" -czf "$work/torn/Atlas-linux.tar.gz" atlas
(cd "$work/torn" && sha256sum Atlas-linux.tar.gz > Atlas-linux.tar.gz.sha256)
! update torn || fail "it says that it works"
[ "$old" = "$(< version)" ] || fail "the old version isn't back"
[ -z "$(docker images -q atlas-server:9.0.1-broken)$(docker images -q atlas-server:9.0.2-torn)" ] || fail "versions that don't work are kept"
works

say "an update that works"
release good 9.0.3-good
update good
[ "$(< version)" = 9.0.3-good ] && [ "$settings" = "$(< .env)" ] || fail "it isn't there, or settings were lost"
[[ "$(docker inspect -f '{{.Config.Image}}' "$name")" == *9.0.3-good ]] || fail "docker runs another version"
works
! docker image inspect "atlas-server:$old" > /dev/null 2>&1 || fail "the old version is still kept"

say "removing it, but not the settings"
printf 'y\nn\n' | ./uninstall.sh
[ -z "$(containers)" ] && [ -f .env ] || fail "something is left, or the settings are gone"
printf 'n\n' | ./install.sh
works

say "removing all of it"
echo film > "$media/Movies/film.mkv"
printf 'y\ny\n' | ./uninstall.sh
[ -z "$(docker ps -aq --filter "label=com.docker.compose.project=$name")" ] || fail "containers are left"
[ ! -e .env ] && [ ! -e data ] || fail "settings are left"
[ -f "$media/Movies/film.mkv" ] || fail "a film is gone"
! docker network inspect "${name}_default" > /dev/null 2>&1 || fail "its network is left"
say "everything works"

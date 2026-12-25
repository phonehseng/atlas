#!/bin/bash
# what install.sh, login.sh, update.sh and uninstall.sh share. they read it, it does nothing by itself

# the ones that need the vpn. everything else works without it
DOWNLOADS="vpn qbittorrent byparr"

# a setting from .env, without the quotes it may have
setting() { # name, what it is when it isn't there
    local line
    line=$(grep "^$1=" .env 2> /dev/null | tail -1 | cut -d= -f2-) || true
    case "$line" in
        \'*\' | \"*\") line=${line:1:${#line}-2} ;;
    esac
    printf '%s' "${line:-$2}"
}

# single quotes keep signs like $ as they are
keep() { # name, value
    local rest
    rest=$(grep -v "^$1=" .env 2> /dev/null) || true
    printf "%s\n%s='%s'\n" "$rest" "$1" "$2" | sed '/^$/d' > .env.new
    mv .env.new .env
}

# everything that is typed stays visible, so it is clear that something was pasted
ask() { # question, what enter means. the answer is in $answer
    [ -t 0 ] || printf '%s\n' "$1"
    if ! IFS= read -r -e -p "$1" answer; then
        echo
        # nobody is there to ask again
        answer=${2-}
        [ -n "$answer" ] || { echo "There was no answer."; exit 1; }
    fi
    answer=${answer:-${2-}}
}

agrees() { # question, y or n for what enter means
    local answer choice="[Y/n]"
    [ "$2" = y ] || choice="[y/N]"
    ask "$1 $choice " "$2"
    [[ "$answer" =~ ^[Yy] ]]
}

with_downloads() {
    [[ ",$(setting COMPOSE_PROFILES "")," == *,downloads,* ]]
}

add_downloads() {
    local now
    now=$(setting COMPOSE_PROFILES "")
    with_downloads || keep COMPOSE_PROFILES "${now:+$now,}downloads"
}

needs_vpn() { # service
    [[ " $DOWNLOADS " == *" $1 "* ]]
}

# the services this machine runs, after the profiles in .env
services() {
    docker compose config --services
}

# somebody who watches sees how far the downloads are. in a log that would be thousands of lines
up() { # services, or none for all
    if [ -t 1 ]; then docker compose up -d "$@"; else docker compose up -d --quiet-pull "$@"; fi
}

# the vpn may be down, and the rest shouldn't wait for it
start() {
    local all service rest=()
    all=$(services) || return 1
    for service in $all; do
        needs_vpn "$service" || rest+=("$service")
    done
    up "${rest[@]}" || return 1
    if with_downloads && ! up; then
        echo "The VPN doesn't connect, so nothing can be downloaded for now. ./login.sh sets it up again."
    fi
}

answers() { # address
    curl -fsSL -m 5 -o /dev/null "$1" 2> /dev/null
}

# the address on this machine where the programs answer
near() {
    local place
    place=$(setting LISTEN 127.0.0.1)
    [ "$place" != 0.0.0.0 ] || place=127.0.0.1
    printf '%s' "$place"
}

works() { # service
    case "$1" in
        atlas) answers "http://127.0.0.1:$(setting ATLAS_PORT 8700)/" ;;
        jellyfin) answers "http://127.0.0.1:$(setting JELLYFIN_PORT 8096)/health" ;;
        prowlarr) answers "http://$(near):$(setting PROWLARR_PORT 9696)/ping" ;;
        radarr) answers "http://$(near):$(setting RADARR_PORT 7878)/ping" ;;
        sonarr) answers "http://$(near):$(setting SONARR_PORT 8989)/ping" ;;
        bazarr) answers "http://$(near):$(setting BAZARR_PORT 6767)/" ;;
        *)
            local id state
            id=$(docker compose ps -aq "$1") && [ -n "$id" ] || return 1
            state=$(docker inspect -f '{{.State.Running}} {{if .State.Health}}{{.State.Health.Status}}{{end}}' "$id")
            [ "$state" = "true " ] || [ "$state" = "true healthy" ]
            ;;
    esac
}

# prints the services that don't answer, once all do or the time is over
unwell() { # seconds
    local bad service all end=$((SECONDS + $1))
    all=$(services) || return 1
    while true; do
        bad=""
        for service in $all; do
            works "$service" || bad+="$service "
        done
        if [ -z "$bad" ] || [ "$SECONDS" -ge "$end" ]; then break; fi
        sleep 3
    done
    printf '%s' "$bad"
}

# what the containers of this group run: the service, the name of its image, and which one exactly
running() {
    local ids
    ids=$(docker compose --profile downloads --profile jellyfin ps -aq) || return 1
    [ -n "$ids" ] || return 0
    # shellcheck disable=SC2086 # one word for each container
    docker inspect -f '{{index .Config.Labels "com.docker.compose.service"}} {{.Config.Image}} {{.Image}}' $ids
}

# a release brings atlas ready made. docker only has to take the file, so it needs no compiler and no builder
load_atlas() {
    [ -f version ] || return 0
    local machine image
    image="atlas-server:$(< version)"
    machine=$(docker version -f '{{.Server.Arch}}')
    [ -f "program/$machine/atlas-server" ] || {
        echo "Atlas needs a 64-bit system, for an Intel, AMD or ARM processor. Docker here is for $machine."
        return 1
    }
    docker image inspect "$image" > /dev/null 2>&1 && return
    tar -C "program/$machine" --owner=0 --group=0 --mode=0755 -c atlas-server |
        docker import --platform "linux/$machine" -c 'USER 1000:1000' -c 'ENTRYPOINT ["/atlas-server"]' - "$image" > /dev/null
}

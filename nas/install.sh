#!/bin/bash
# installs atlas on a linux machine with docker: asks what it has to know, starts everything and connects it.
# safe to run again. what was answered before stays, and only what is missing is asked for
#
#   ./install.sh                     asks for the folder with the films and shows
#   ./install.sh /mnt/data/media     takes this one
set -euo pipefail
cd "$(dirname "$0")"
here=$(pwd -P)
# shellcheck source=parts.sh
. ./parts.sh

admin() {
    if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi
}

# --- what has to be on the machine

add_package() { # what it is for, names it has in different systems
    local what=$1 name
    shift
    agrees "$what isn't on this machine. Install it now? It asks for your password." n || return 1
    if command -v apt-get > /dev/null; then
        admin apt-get update -q
        for name; do admin apt-get install -yq "$name" && return; done
    elif command -v dnf > /dev/null; then
        for name; do admin dnf install -y "$name" && return; done
    elif command -v pacman > /dev/null; then
        for name; do admin pacman -Sy --noconfirm "$name" && return; done
    elif command -v zypper > /dev/null; then
        for name; do admin zypper --non-interactive install "$name" && return; done
    fi
    return 1
}

# docker lets in who belongs to its group, which a terminal only notices when it is opened anew
again_as_member() {
    if [ -n "${ATLAS_AGAIN:-}" ] || ! command -v sg > /dev/null; then
        echo "Sign out of this machine and in again, then run ./install.sh once more."
        exit 1
    fi
    export ATLAS_AGAIN=1
    exec sg docker -c "$(printf '%q ' "$here/install.sh" "$@")"
}

check_docker() {
    local why me
    if ! command -v docker > /dev/null; then
        echo "Atlas runs in Docker, which isn't on this machine."
        agrees "Install it now, with the script from docker.com? It asks for your password." n || {
            echo "Install Docker first: https://docs.docker.com/engine/install"
            exit 1
        }
        curl -fsSL --proto '=https' https://get.docker.com -o data/get-docker.sh
        admin sh data/get-docker.sh
        rm data/get-docker.sh
    fi
    if ! why=$(docker info 2>&1); then
        me=$(id -un)
        if [[ "$why" == *"ermission denied"* ]]; then
            if [[ " $(id -nG "$me") " != *" docker "* ]]; then
                echo "$me isn't allowed to use Docker yet. Who may use it can change everything on this machine."
                agrees "Allow $me to use Docker? It asks for your password." n || {
                    echo "You can also do it yourself: sudo usermod -aG docker $me"
                    exit 1
                }
                admin usermod -aG docker "$me"
            fi
            again_as_member "$@"
        fi
        echo "Docker is installed but doesn't run."
        if command -v systemctl > /dev/null && agrees "Start it now, and with the machine from now on?" n; then
            admin systemctl enable --now docker || true
        fi
        why=$(docker info 2>&1) || {
            [[ "$why" != *"ermission denied"* ]] || again_as_member "$@"
            echo "Start Docker, then run ./install.sh again."
            exit 1
        }
    fi
    if ! docker compose version > /dev/null 2>&1; then
        add_package "Docker Compose" docker-compose-plugin docker-compose-v2 docker-compose || true
        docker compose version > /dev/null 2>&1 || {
            echo "Atlas needs Docker Compose: https://docs.docker.com/compose/install/linux"
            exit 1
        }
    fi
    local compose
    compose=$(docker compose version --short)
    if [ "$(printf '%s\n' 2.24.0 "${compose#v}" | sort -V | head -1)" != 2.24.0 ]; then
        echo "Docker Compose is version $compose, and Atlas needs 2.24 or newer: https://docs.docker.com/compose/install/linux"
        exit 1
    fi
}

# --- questions, only the first time

# whether nothing else on the machine listens there
free() { # address, ports
    python3 - "$@" <<'END'
import socket, sys
for port in sys.argv[2:]:
    with socket.socket() as one:
        one.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            one.bind((sys.argv[1], int(port)))
        except OSError:
            sys.exit(1)
END
}

free_from() { # address, first port to try
    local port=$2
    until free "$1" "$port"; do port=$((port + 1)); done
    echo "$port"
}

choose_media() {
    media=${1:-}
    if [ -z "$media" ]; then
        echo "Which folder are your films and shows in, or should they go to? It is best on the disk with the most space."
        ask "Folder [$HOME/Media]: " "$HOME/Media"
        media=$answer
    fi
    media=${media/#\~/$HOME}
    media=$(realpath -m -- "$media")
    # docker reads a colon as the end of the path
    if [[ "$media" == / || "$media" == *[:\'\"]* ]]; then
        echo "$media can't be used. Choose a folder without : or quotes in its name."
        exit 1
    fi
    if [ ! -d "$media" ]; then
        agrees "There is no folder $media. Make it?" y || exit 1
        mkdir -p "$media" 2> /dev/null || {
            echo "You aren't allowed to make a folder there. These two lines do it, then run ./install.sh again:"
            printf '  sudo mkdir -p %q\n  sudo chown %q %q\n' "$media" "$(id -un)" "$media"
            exit 1
        }
        [ "$(id -u)" != 0 ] || made_media=yes
    fi
    if [ ! -w "$media" ]; then
        echo "You aren't allowed to put files in $media. This line changes it, then run ./install.sh again:"
        printf '  sudo chown %q %q\n' "$(id -un)" "$media"
        exit 1
    fi
    if [[ "$(docker info -f '{{.DockerRootDir}}')" == /var/snap/* && "$media" != /home/* ]]; then
        echo "Docker is from the snap store here, and can only see folders in /home. Choose one there, or install Docker"
        echo "from docker.com instead: https://docs.docker.com/engine/install"
        exit 1
    fi
}

# the programs give the files to somebody. that is who runs this, and never root
choose_person() {
    person=$(id -u) group=$(stat -c %g "$media")
    if [ "$person" = 0 ]; then
        person=${SUDO_UID:-$(stat -c %u "$media")}
        [ "$person" != 0 ] || person=1000
        [ "$group" != 0 ] || group=${SUDO_GID:-$person}
        [ "$group" != 0 ] || group=$person
    elif [ "$group" = 0 ]; then
        group=$(id -g)
    fi
}

library_folders() {
    local folder missing=()
    for folder in Movies TVShows Anime; do
        [ -d "$media/$folder" ] || missing+=("$folder")
    done
    [ ${#missing[@]} -gt 0 ] || return 0
    echo "Atlas keeps films in Movies, shows in TVShows and anime in Anime. Not there yet: ${missing[*]}"
    agrees "Make them in $media?" y || {
        echo "Without them, nothing can be downloaded for: ${missing[*]}"
        return 0
    }
    for folder in "${missing[@]}"; do
        mkdir "$media/$folder"
        [ "$(id -u)" != 0 ] || chown "$person:$group" "$media/$folder"
    done
}

is_jellyfin() { # address
    [[ "$(curl -fsS -m 5 "$1/System/Info/Public" 2> /dev/null)" == *'"ProductName":"Jellyfin'* ]]
}

# while it starts, it says so in other words or not at all
comes_up() { # address, seconds
    local end=$((SECONDS + $2))
    until is_jellyfin "$1"; do
        [ "$SECONDS" -lt "$end" ] || return 1
        sleep 3
    done
}

choose_jellyfin() {
    local port place containers
    containers=$(docker ps --format '{{.Image}} {{.Ports}}' | grep -i jellyfin | sed -n 's/.*:\([0-9]*\)->8096.*/\1/p') || containers="" # there is none
    for port in $(printf '%s\n' 8096 "$containers" | sort -u); do
        place="http://127.0.0.1:$port"
        if grep -qx "$port" <<< "$containers" || [[ "$(curl -s -m 5 "$place/System/Info/Public")" == *[Jj]ellyfin* ]]; then
            is_jellyfin "$place" || echo "Waiting for the Jellyfin on port $port, which is just starting."
            comes_up "$place" 120 || continue
            if agrees "There is a Jellyfin on this machine already, on port $port. Use it?" y; then
                settings+=("JELLYFIN_PORT=$port")
                return
            fi
        fi
    done
    echo "Jellyfin plays the films and keeps the accounts. Which one should Atlas use?"
    echo "  1  a new one on this machine, set up for you"
    echo "  2  one that is on another machine"
    ask "1 or 2 [1]: " 1
    if [ "$answer" != 2 ]; then
        port=$(free_from 0.0.0.0 8096)
        settings+=("COMPOSE_PROFILES=jellyfin" "JELLYFIN=http://jellyfin:8096" "JELLYFIN_PORT=$port")
        return
    fi
    while true; do
        ask "Its address, like 192.168.1.20:8096: "
        place=${answer%/}
        [[ "$place" == *://* ]] || place="http://$place"
        is_jellyfin "$place" && break
        echo "No Jellyfin answers at $place."
    done
    settings+=("JELLYFIN=$place" "JELLYFIN_PUBLIC=$place")
}

time_zone() {
    local zone
    zone=$(timedatectl show -p Timezone --value 2> /dev/null) || zone=""
    [ -n "$zone" ] || zone=$(cat /etc/timezone 2> /dev/null) || zone=""
    [ -n "$zone" ] || zone=$(readlink -f /etc/localtime | sed -n 's|.*/zoneinfo/||p')
    echo "${zone:-Etc/UTC}"
}

first_time() {
    local first name usual port one
    settings=()
    choose_media "${1:-}"
    choose_person
    [ -z "${made_media:-}" ] || chown "$person:$group" "$media"
    library_folders
    choose_jellyfin
    settings+=("PUID=$person" "PGID=$group" "TZ=$(time_zone)" "MEDIA=$media" "LISTEN=127.0.0.1")
    [ "$project" = atlas ] || settings+=("COMPOSE_PROJECT_NAME=$project")
    # atlas has six ports in a row: its page, and a door to each program
    first=8700
    until free 0.0.0.0 $(seq "$first" $((first + 5))); do first=$((first + 10)); done
    [ "$first" = 8700 ] || settings+=("ATLAS_PORT=$first" "ATLAS_LAST_PORT=$((first + 5))")
    while read -r name usual; do
        port=$(free_from 127.0.0.1 "$usual")
        [ "$port" = "$usual" ] || settings+=("${name}_PORT=$port")
    done <<< $'PROWLARR 9696\nRADARR 7878\nSONARR 8989\nBAZARR 6767\nQBITTORRENT 8085'
    # all at once, so an install that was stopped halfway asks again
    for one in "${settings[@]}"; do
        printf "%s='%s'\n" "${one%%=*}" "${one#*=}"
    done > .env.new
    mv .env.new .env
}

# --- jellyfin's first account

wizard_open() {
    [[ "$(curl -fsS -m 5 "$1/System/Info/Public" 2> /dev/null)" == *'"StartupWizardCompleted":false'* ]]
}

# until it has an account, whoever opens a new jellyfin first becomes its administrator. so it only answers on this
# machine until then
settle_jellyfin() {
    local address name
    address="http://127.0.0.1:$(setting JELLYFIN_PORT 8096)"
    echo "Waiting for Jellyfin, which takes a minute the first time."
    comes_up "$address" 180 || { echo "Jellyfin doesn't answer. This shows why: docker compose logs jellyfin"; exit 1; }
    if wizard_open "$address"; then
        echo
        echo "Choose the name and password you will sign in with, in Atlas and in Jellyfin's apps on TVs and phones."
        ask "Name [$(id -un)]: " "$(id -un)"
        name=$answer
        while true; do
            ask "Password, at least 8 characters: "
            [ ${#answer} -lt 8 ] || break
            echo "That has ${#answer} characters."
        done
        printf '%s\n%s\n' "$name" "$answer" | ./jellyfin.py "$address"
    fi
    if [ "$(setting JELLYFIN_LISTEN 127.0.0.1)" != 0.0.0.0 ]; then
        keep JELLYFIN_LISTEN 0.0.0.0
        docker compose up -d jellyfin
    fi
}

warn_about_jellyfin() {
    local address
    address=$(setting JELLYFIN "http://127.0.0.1:$(setting JELLYFIN_PORT 8096)")
    if wizard_open "$address"; then
        echo
        echo "IMPORTANT: Jellyfin has no account yet. Whoever opens it first becomes its administrator, and you can't sign"
        echo "in to Atlas before. Open it now and finish its setup: ${address/127.0.0.1/$home_address}"
    fi
    if ! docker compose exec -T atlas /atlas-server jellyfin > /dev/null 2>&1; then
        echo
        echo "Atlas can't reach Jellyfin, so nobody can sign in yet."
        # the one in the group and those on other machines aren't behind this machine's firewall
        [ -n "$(setting JELLYFIN "")" ] || {
            echo "A firewall on this machine often is the reason. With ufw, this line lets Atlas through:"
            echo "  sudo ufw allow from 172.16.0.0/12 to any port $(setting JELLYFIN_PORT 8096) proto tcp"
        }
    fi
}

# --- the whole way

mkdir -p data
command -v curl > /dev/null || add_package curl curl || { echo "Atlas needs curl."; exit 1; }
command -v python3 > /dev/null || add_package "Python 3" python3 python || { echo "Atlas needs Python 3."; exit 1; }
check_docker "$@"

project=${COMPOSE_PROJECT_NAME:-$(setting COMPOSE_PROJECT_NAME atlas)}
# containers have one name on the whole machine, so an atlas in another folder is brought up to date instead
other=$(docker ps -a --filter "label=com.docker.compose.project=$project" --format '{{.Label "com.docker.compose.project.working_dir"}}' | sort -u | head -1)
if [ -n "$other" ] && [ "$(realpath -m "$other")" != "$here" ]; then
    if [ ! -f "$other/connect.py" ] || [ ! -f "$other/.env" ]; then
        echo "Something else on this machine is called $project, from $other. Nothing was changed. To install Atlas under"
        echo "another name: COMPOSE_PROJECT_NAME=atlas-media ./install.sh"
        exit 1
    fi
    echo "Atlas is installed already, in $other."
    if [ -f version ] && agrees "Bring that one up to this version, with all its settings?" y; then
        exec ./update.sh into "$other"
    fi
    echo "Nothing was changed. This updates it: $other/update.sh"
    exit 1
fi

if [ -f .env ]; then
    echo "Atlas is set up here already, for $(setting MEDIA ""). Your settings stay."
    media=$(setting MEDIA "")
    [ -d "$media" ] || { echo "The folder $media isn't there. Is its disk connected?"; exit 1; }
else
    first_time "$@"
fi
if [ -f vpn.env ]; then add_downloads; fi

# made beforehand, because docker would make them as root. hidden ones aren't listed by media servers
owned=()
for folder in data/{vpn,qbittorrent,prowlarr,radarr,sonarr,bazarr,atlas,jellyfin/config,jellyfin/cache} "$media"/.atlas-{downloads,bin,backup}; do
    [ -d "$folder" ] || { mkdir -p "$folder" && owned+=("$folder"); }
done
if [ "$(id -u)" = 0 ]; then
    chown "$(setting PUID 1000):$(setting PGID 1000)" data .env "${owned[@]}"
fi
# the settings hold the keys of the programs, which are nobody else's business
if [ -O "$media/.atlas-backup" ] || [ "$(id -u)" = 0 ]; then chmod 700 "$media/.atlas-backup"; fi
# a pc that is connected at home finds this machine through tailscale from elsewhere
if [ -z "$(setting AWAY "")" ] && command -v tailscale > /dev/null && away=$(tailscale ip -4 2> /dev/null); then
    keep AWAY "$(head -1 <<< "$away")"
fi

echo "Fetching the programs and starting them. The first time takes several minutes."
load_atlas
start || { echo "Not everything could be started. The reason is above. Run ./install.sh again once it is solved."; exit 1; }
if [[ ",$(setting COMPOSE_PROFILES "")," == *,jellyfin,* ]]; then settle_jellyfin; fi
echo "Connecting the programs."
./connect.py || echo "Not everything is connected yet, for the reason above. ./install.sh tries it again."
if [ ! -f vpn.env ]; then
    echo
    echo "Downloads only ever go through a VPN. Without one, Atlas plays what you have and gets nothing new."
    if agrees "Set up your VPN now?" n; then
        ./login.sh || echo "Everything else is ready. ./login.sh sets up the VPN later."
    else
        echo "./login.sh sets it up later."
    fi
fi

home_address=$(ip -4 route get 1.1.1.1 2> /dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p')
home_address=${home_address:-$(hostname -I 2> /dev/null | cut -d' ' -f1)}
home_address=${home_address:-127.0.0.1}
bad=$(unwell 90)
warn_about_jellyfin
echo
for service in $bad; do
    echo "$service doesn't answer yet. This shows why: docker compose logs $service"
done
port=$(setting ATLAS_PORT 8700)
echo "Atlas is ready. Open it on any phone or computer at home, and sign in with your Jellyfin account:"
echo
echo "  http://$home_address:$port"
echo
[ "$port" = 8700 ] || echo "Port 8700 was taken, so type the whole address in Atlas on a PC, with the :$port."
echo "Everything of Atlas is in $here, so keep this folder. ./update.sh there updates it, and"
echo "./uninstall.sh removes it."

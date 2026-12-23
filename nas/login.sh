#!/bin/bash
# asks for the vpn login and starts the downloads. the login stays on the nas, in a file only its owner can read
set -euo pipefail
cd "$(dirname "$0")"

# reads into $password and shows a star for each character, so it is clear that something was pasted
read_password() {
    local key
    password=""
    printf "Password: "
    while IFS= read -r -s -n1 key && [ -n "$key" ]; do
        case "$key" in
            $'\x7f' | $'\b') [ -z "$password" ] || { password=${password%?}; printf '\b \b'; } ;;
            [[:print:]]) password+=$key; printf '*' ;;
        esac
    done
    echo "  (${#password} characters)"
}

nordvpn() {
    local user again
    echo "NordVPN service credentials, from your Nord Account under NordVPN, manual setup."
    read -r -p "Username: " user
    # a password pasted twice is refused without saying why. nordvpn's are 24 long
    while true; do
        read_password
        [ "${#password}" -eq 24 ] && break
        read -r -p "NordVPN's are normally 24 characters. Try again? [Y/n] " again
        [[ "$again" =~ ^[Nn] ]] && break
    done
    [ -n "$user" ] && [ -n "$password" ] || { echo "Both are needed. Nothing was changed."; exit 1; }
    rm -f vpn.env data/vpn/wireguard/wg0.conf
    # single quotes keep signs like $ as they are
    printf "%s='%s'\n" VPN_SERVICE_PROVIDER nordvpn VPN_TYPE openvpn OPENVPN_USER "$user" OPENVPN_PASSWORD "$password" SERVER_COUNTRIES "United States" SERVER_CATEGORIES P2P > vpn.env
}

# proton, mullvad and most others give a file for wireguard, which has everything in it
wireguard() {
    local file text host place
    echo "On your VPN's website, make a WireGuard file for Linux or a router. Proton: Downloads, WireGuard configuration."
    echo "Mullvad: WireGuard configuration. Choose a server that allows P2P, which Proton's free ones don't. Then copy the"
    echo "file to this machine."
    read -r -e -p "Where is the file? " file
    file=${file/#\~/$HOME}
    [ -f "$file" ] || { echo "There is no file $file. Nothing was changed."; exit 1; }
    text=$(tr -d '\r' < "$file")
    for part in '\[Interface\]' 'PrivateKey *=' 'Address *=' '\[Peer\]' 'PublicKey *=' 'Endpoint *='; do
        grep -q "^ *$part" <<< "$text" || { echo "This isn't a complete WireGuard file. Nothing was changed."; exit 1; }
    done
    # the container has no way to look up a name before the vpn is there
    host=$(sed -n 's/^ *Endpoint *= *\(.*\):[0-9]* *$/\1/p' <<< "$text" | head -1)
    if [[ "$host" =~ [a-zA-Z] && "$host" != *:* ]]; then
        place=$(getent ahostsv4 "$host" | awk 'NR == 1 { print $1 }')
        [ -n "$place" ] || { echo "$host can't be found. Nothing was changed."; exit 1; }
        text=${text/"$host"/$place}
    fi
    # docker's networks have no ipv6 unless somebody set it up
    text=$(awk -F ' *= *' '$1 ~ /^ *(Address|AllowedIPs)$/ { n = split($2, all, / *, */); line = ""; for (i = 1; i <= n; i++) if (all[i] !~ /:/) line = line (line == "" ? "" : ", ") all[i]; if (line != "") print $1 " = " line; next } { print }' <<< "$text")
    mkdir -p data/vpn/wireguard
    rm -f vpn.env data/vpn/wireguard/wg0.conf
    printf '%s\n' "$text" > data/vpn/wireguard/wg0.conf
    printf "%s='%s'\n" VPN_SERVICE_PROVIDER custom VPN_TYPE wireguard > vpn.env
}

# what is written here is for its owner only
umask 077
echo "Which VPN do you have?"
echo "  1  NordVPN"
echo "  2  another one, like Proton VPN or Mullvad"
read -r -p "1 or 2: " which
case "$which" in
    1) nordvpn ;;
    2) wireguard ;;
    *) echo "Nothing was changed."; exit 1 ;;
esac
echo "Saved. Starting the VPN, which can take a minute."
docker compose --profile downloads up -d --quiet-pull && echo "It works." || echo "The VPN didn't connect. Check the login and run this again."

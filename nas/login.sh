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
umask 077
rm -f vpn.env
# single quotes keep signs like $ as they are
printf "%s='%s'\n" VPN_SERVICE_PROVIDER nordvpn VPN_TYPE openvpn OPENVPN_USER "$user" OPENVPN_PASSWORD "$password" SERVER_COUNTRIES "United States" SERVER_CATEGORIES P2P > vpn.env
echo "Saved. Starting the VPN, which can take a minute."
docker compose --profile downloads up -d --quiet-pull && echo "It works." || echo "The VPN didn't connect. Check the login and run this again."

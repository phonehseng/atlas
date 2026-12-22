#!/bin/bash
# asks for the vpn login and starts the downloads. the login stays on the nas, in a file only its owner can read
set -euo pipefail
cd "$(dirname "$0")"
echo "NordVPN service credentials, from your Nord Account under NordVPN, manual setup."
read -r -p "Username: " user
read -r -s -p "Password (nothing shows while you type): " password
echo
[ -n "$user" ] && [ -n "$password" ] || { echo "Both are needed. Nothing was changed."; exit 1; }
umask 077
rm -f vpn.env
# single quotes keep signs like $ as they are
printf "%s='%s'\n" VPN_SERVICE_PROVIDER nordvpn VPN_TYPE openvpn OPENVPN_USER "$user" OPENVPN_PASSWORD "$password" SERVER_COUNTRIES "United States" SERVER_CATEGORIES P2P > vpn.env
echo "Saved. Starting the VPN, which can take a minute."
docker compose --profile downloads up -d --quiet-pull && echo "It works." || echo "The VPN didn't connect. Check the login and run this again."

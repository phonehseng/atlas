#!/bin/bash
# gets a nas ready for atlas and starts everything that doesn't need the vpn. safe to run again
#
#   ./setup.sh /mnt/data/media     the folder with Movies and TVShows in it
set -euo pipefail
cd "$(dirname "$0")"
media=${1:?"which folder has the movies and shows in it?"}
[ -d "$media" ] || { echo "there is no folder $media"; exit 1; }

# made beforehand, because docker would make them as root
mkdir -p data/{vpn,qbittorrent,prowlarr,radarr,sonarr,bazarr,atlas}
# hidden, so media servers don't list what isn't finished
mkdir -p "$media/.atlas-downloads" "$media/.atlas-bin" "$media/.atlas-backup"
# the settings hold the keys of the programs, which are nobody else's business
chmod 700 "$media/.atlas-backup"

if [ ! -f .env ]; then
    cat > .env <<END
PUID=$(id -u)
PGID=$(stat -c %g "$media")
TZ=$(timedatectl show -p Timezone --value)
MEDIA=$media
LISTEN=127.0.0.1
END
fi
# a pc that is connected at home finds the nas through tailscale from elsewhere
if ! grep -q ^AWAY= .env && command -v tailscale > /dev/null && away=$(tailscale ip -4 2> /dev/null); then
    echo "AWAY=$away" >> .env
fi
docker compose up -d --quiet-pull

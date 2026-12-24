# Atlas on Linux

For any 64-bit Linux machine: a NAS, a home server, a Raspberry Pi 4 or 5, or an ordinary PC. Everything runs in Docker,
and you use it in a browser, on the machine itself or on any phone and computer at home. TVs use the Jellyfin app.

## Install

```bash
curl -fL https://github.com/phonehseng/atlas/releases/latest/download/Atlas-linux.tar.gz | tar xz
cd atlas
./install.sh
```

It asks a few questions, and Enter takes the usual answer:

1. **Docker**, if it isn't there. It is installed only if you say yes.
2. **The folder** with your films and shows. Atlas uses `Movies`, `TVShows` and `Anime` in it, and makes the ones that are
   missing if you want.
3. **Jellyfin**, which plays everything and keeps the accounts. One that is on the machine already is found and used.
   Otherwise you get a new one, and choose its name and password.
4. **Your VPN**: NordVPN, or a WireGuard file from any other. You can skip it. Then Atlas plays what you have and downloads
   nothing. `./login.sh` sets it up later.

The last lines are the address to open, like `http://192.168.1.20:8700`. Sign in with your Jellyfin account.

Keep the `atlas` folder: the settings are in it. Running `./install.sh` again is safe. It keeps what you chose and asks only
for what is missing.

**With a Jellyfin you had before**, its libraries should be the same three folders. New films show up in Atlas once Jellyfin
has found them.

## Afterwards

| In the `atlas` folder | |
| --- | --- |
| `./update.sh` | gets the newest Atlas and its programs. If something doesn't start, the version from before comes back |
| `./login.sh` | sets up the VPN, or changes it |
| `./uninstall.sh` | removes Atlas. It never touches films and shows, and asks before it deletes settings |
| `docker compose ps` | what is running |
| `docker compose logs sonarr` | what one of them says |

Everything starts again by itself after a restart.

## Good to know

- **Who can get in.** At home, the network only reaches Atlas and the new Jellyfin, and both ask for an account. The
  download programs only answer on the machine itself, or through Atlas under Settings, Download programs. A new Jellyfin
  stays closed to the network until it has an account.
- **Don't open these ports to the internet.** For watching away from home, install [Tailscale](https://tailscale.com) on the
  machine and on your phone.
- **When a port is taken**, `install.sh` chooses another one and says which.
- **A firewall** (`ufw`) can keep Atlas from reaching a Jellyfin that runs outside Docker. `install.sh` notices, and shows the
  line that helps.
- **A VPN in a virtual machine or an LXC container** needs TUN, which is turned on in the settings of that container.
- **Your own changes** to the containers go into `compose.override.yaml` beside `compose.yaml`, where an update leaves them.
  This lets the new Jellyfin use Intel or AMD graphics for videos that a TV can't play as they are. The number comes from
  `stat -c %g /dev/dri/renderD128`:

  ```yaml
  services:
    jellyfin:
      devices: ["/dev/dri:/dev/dri"]
      group_add: ["992"]
  ```

  Then run `docker compose up -d`, and choose VAAPI or QuickSync in Jellyfin under Dashboard, Playback.

## Installed with git

An Atlas from `git clone` keeps working, and its `./update.sh` gets the newest from git and builds it on the machine. To
change to the ready-made one, unpack the release somewhere else and run its `install.sh`. It finds the other one and brings
it up to date in its own folder, with all its settings.

## The older guided setup

The [guided setup](linux-guided-setup.md) is another way, from before this one. It has to be built first, asks its questions in a
browser, and installs the Media Hub instead of Atlas's page. Choose it only if you want its other programs. Don't put both on
one machine.

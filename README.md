# Atlas

Your films and shows in one small app: find something, get it, watch it.

<p align="center">
  <img src="docs/images/home.jpg" width="900" alt="The first page of Atlas, with rows of films and shows">
</p>

Atlas is a native Windows app. It can work by itself, or together with a NAS that keeps the library and does the
downloading, with a web page for your phone and everybody else at home.

## What it does

- **Nothing to set up to watch.** Choose the folder your videos are in. Atlas finds the pictures, descriptions and
  episodes, and leaves your files where they are.
- **Light.** One window without a browser inside. It does nothing while you do nothing, and nothing keeps running after
  you close it.
- **Your library and what to get next.** Continue watching, films, shows and anime, with suggestions from what you watch
  in between. Those are only titles you don't have yet: they are greyed out, one click away.
- **A good player.** Subtitles that stay the way you set them, speed, skipping the intro, sharper pictures for small
  videos, and a small window that stays on top while you do something else.
- **Downloads only when you ask.** Atlas opens the programs it needs, turns on the VPN for them and nothing else, and
  closes everything again when it is done.
- **Live TV** from your own channels, if you make them with [Tunarr](https://tunarr.com).

<table>
  <tr>
    <td width="50%"><img src="docs/images/title.jpg" alt="The page of a film, with its description"><br><sub>A film, and whether it is worth your evening</sub></td>
    <td width="50%"><img src="docs/images/live-tv.png" alt="The guide of Live TV"><br><sub>Live TV: what is on now, and what comes next</sub></td>
  </tr>
</table>

<p align="center">
  <img src="docs/images/player.jpg" width="900" alt="The player, with its controls below the picture"><br>
  <sub>The player</sub>
</p>

## Install

**On Windows** 10 (1809) or 11, 64-bit, run [Atlas-Setup.exe](https://github.com/phonehseng/atlas/releases/latest/download/Atlas-Setup.exe).
It needs no administrator. It isn't signed, so Windows may say that it protected your PC: choose More info, then Run anyway.

**To download things**, Atlas uses qBittorrent, Prowlarr, Sonarr and Radarr. When they aren't on the PC, Atlas offers a
guided setup that installs and connects them. Which sites are searched is your choice, under Settings. Only download
what you are allowed to.

**On Linux**, on a NAS, a home server, a Raspberry Pi or a PC, 64-bit:

```
curl -fL https://github.com/phonehseng/atlas/releases/latest/download/Atlas-linux.tar.gz | tar xz
cd atlas
./install.sh
```

It asks for the folder with your films and shows, uses your Jellyfin or sets one up, and ends with the address to open in a
browser. It needs Docker, and offers to install it. `./update.sh` updates everything later on.
[More about Linux](docs/linux.md)

## On a NAS or another Linux machine

<img align="right" src="docs/images/phone.jpg" width="230" alt="Atlas on a phone">

It finds, downloads and files things without a PC, and its page works on a phone, a tablet and a computer. TVs use the
Jellyfin app.

- Jellyfin's administrators get things right away and approve what others ask for. `DECIDES=name` in `.env` lets more
  people do that.
- Get a whole show, a season or one episode. **Follow new episodes** fetches the ones still to come.
- qBittorrent has no network but the VPN's, and the download programs only answer on the NAS itself.
- What you delete stays in `.atlas-bin` beside the library for 14 days.
- The settings are copied to `.atlas-backup` every day and kept for a week.

`docker exec atlas /atlas-server status` says in a terminal what is going on.

**A PC with a NAS:** in Atlas on the PC, open Settings, then Your NAS, and press Find my NAS. The PC then plays what is on
the NAS, and what you get is downloaded there. **Keep on this PC** copies a film or a season for places with slow
internet. With Tailscale on both, it works away from home too.

<br clear="right">

## Live TV

Tunarr makes TV channels out of videos you have. Atlas shows what is on and plays them. Without channels, nothing about
it appears.

- **On the NAS**, Atlas finds a Tunarr that runs beside it or beside Jellyfin. If yours is somewhere else, type its
  address under Settings, Live TV. Only people who are signed in can watch.
- **On a PC** connected to that NAS there is nothing to set up. Without a NAS, type the address in Settings, Live TV.

A channel nobody was watching takes up to half a minute to start.

## VPN

Open Settings, then VPN, and choose yours. NordVPN needs the service credentials from your Nord Account. Proton VPN,
Mullvad, Surfshark, Private Internet Access, Windscribe, AirVPN, IVPN and any other work with their WireGuard (`.conf`)
or OpenVPN (`.ovpn`) file. Windows asks for permission once.

Only downloads and searches go through it. Everything else on the PC keeps its normal connection. While the VPN is off,
downloads stop; they never use the home connection. If you want your VPN on for the whole PC instead, choose that on the
same page.

Free plans rarely work: Proton VPN's blocks torrents, and Windscribe and PrivadoVPN only give files to paying customers.

## Keys while watching

| Key | |
| --- | --- |
| Space, K | pause |
| ← →, J L | back or forward 10 seconds |
| ↑ ↓, M | volume, sound off |
| C | subtitles on or off |
| G H | subtitles earlier or later |
| [ ] | slower or faster |
| S | skip the intro |
| N | next episode |
| F, P | full screen, small window |
| ↑ ↓, Page Up, Page Down | with Live TV: channel up or down |

## More help

[Atlas on Linux](docs/linux.md) · [the guided setup on Windows](docs/windows.md) · [after the setup](docs/after-setup.md) ·
[how it works](docs/how-it-works.md) · [when something is wrong](docs/troubleshooting.md)

## Build

```powershell
powershell -ExecutionPolicy Bypass -File native\package\build.ps1
```

It needs Rust (GNU toolchain), Go, 7-Zip and Inno Setup 6, and puts `Atlas-Setup.exe` in `dist`.

`nas/package/build.sh` makes the version for Linux, `Atlas-linux.tar.gz`, on any Linux machine with Docker.
`test/linux-release.sh` installs that file, updates it and removes it again.

Every file says at its top what it is for. These are good places to start reading:

| | |
|---|---|
| [native/src/app.rs](native/src/app.rs) | the window's state. What it does is in [app](native/src/app): playing, moving between pages, the mouse and keys |
| [native/src/page.rs](native/src/page.rs) | how the pages look, each in its own file in [page](native/src/page) |
| [native/src/get](native/src/get/mod.rs) | getting a title, shared with the NAS: asking for it, following it, cancelling it |
| [native/src/tunarr.rs](native/src/tunarr.rs) | the TV channels and what is on, shared with the NAS |
| [server](server/src/main.rs) | the version for Linux and a NAS, and its web page |
| [nas](nas/install.sh) | how that one is installed, connected and updated |
| [internal](internal) | the guided setup |

`cargo fmt` lays out the code. `cargo test` in `native` and in `server`, `go test ./...` and
`node --test test/*.test.js` test it.

## Credits

[mpv](https://mpv.io) and [FFmpeg](https://ffmpeg.org) play the videos. Descriptions come from
[TVmaze](https://www.tvmaze.com) (CC BY-SA) and [Cinemeta](https://www.stremio.com), and episode lengths from the list
[Sonarr](https://sonarr.tv) goes by. [Anime4K](https://github.com/bloc97/Anime4K) (MIT) sharpens drawn pictures.

The pictures on this page show a made-up library. Big Buck Bunny, Sintel and Caminandes are © Blender Foundation,
[CC BY](https://creativecommons.org/licenses/by/3.0/).

Atlas is licensed under the [GPL-3.0](LICENSE).

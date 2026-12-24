# Atlas

Your films and shows on your PC, in one small app: find something, get it, watch it.

- **Nothing to set up to watch.** Choose the folder your videos are in, and Atlas finds the pictures, descriptions
  and episodes by itself. The files stay where they are and keep their names.
- **Light.** One native window without a browser inside. It uses no processor time while you do nothing, and nothing
  keeps running after you close it.
- **Suggestions** from what you watch, and more of them for as long as you scroll. What you don't have yet is greyed out,
  one click away.
- **Previews and descriptions** before you decide, with trailers for what you do not have yet.
- **A smooth player** (mpv) with a small window that stays on top when you minimize, and sharper pictures for videos
  that are smaller than your screen. Resting the mouse on the timeline shows a picture of that moment.
- **Everything a player needs**: subtitles with their size and timing, your own subtitle files, speed, skipping ten seconds
  or the intro, and a choice of how videos are sharpened. Subtitles stay on, or off, for everything once you choose.
- **Downloads only when you ask.** Atlas opens the programs it needs, connects your VPN, and closes both again when it
  is done. It asks before it interrupts anything.
- **Your resolution.** Pick Auto, 4K, 1080p or 720p under Get. While nobody has it, you get the best below it. Atlas remembers it for the next title.
- **A queue.** When nobody has a title yet, Atlas keeps it and looks again by itself while it is open.
- **Live TV**, if you make your own channels with [Tunarr](https://tunarr.com). Everybody else never sees it.
- **Save space**, off until you turn it on: makes what you have watched smaller, at the same size on screen. The
  originals go to the Recycle Bin.

## Install

Run `Atlas-Setup.exe`. It needs Windows 10 (1809) or 11, 64-bit, and no administrator.

To download things, Atlas uses qBittorrent, Prowlarr, Sonarr and Radarr. When they aren't on the PC yet, Atlas offers a
guided setup for them. Which sites are searched is your choice, under **Settings**; the Internet
Archive is there from the start. A list can be saved to a file and given to somebody else.

Only download what you are allowed to.

### Keys while watching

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

### On a NAS

Atlas can run on a Linux machine with Docker, next to a Jellyfin that is there already. It finds, downloads and files
things without a PC, and serves a page to watch and ask for them on. People sign in with their Jellyfin account.

```
git clone https://github.com/phonehseng/atlas && cd atlas/nas
./setup.sh /mnt/data/media     # the folder with Movies, TVShows and Anime in it
./login.sh                     # your VPN: NordVPN, or a WireGuard file from any other
./update.sh                    # later on: updates everything and removes the old versions
./connect.py
```

Then open `http://the-nas:8700`. `docker exec atlas /atlas-server status` says in a terminal what is going on. TVs use
the Jellyfin app. The download programs only answer on the NAS itself, and qBittorrent has no network but the VPN's.

Everybody signs in with their Jellyfin account. Its administrators get things right away and approve what others ask for;
`DECIDES=name` in `.env` lets more people do that. A show can be got whole, by season or by episode, and "Follow new
episodes" fetches the ones still to come. What is deleted in Atlas stays in `.atlas-bin` beside the library for 14 days. A download that stands still for six hours is
replaced by another copy. The settings of Atlas and its programs are copied to `.atlas-backup` every day and kept for a
week; Sonarr, Radarr and Prowlarr take theirs back under System, Backup.

#### A PC with a NAS

Nobody needs both, but they work together. In Atlas on the PC, open Settings, then Your NAS, and press Find my NAS. The
NAS's page opens in the browser with a code; sign in there and press Connect. After that the PC plays everything on the
NAS, and what you get is downloaded there. A title that is in both places is shown once and played from the PC.

Press Keep on this PC on a movie or a season to copy it for somewhere with slow internet. Copies go to `Videos\Atlas`, or
to the disk with the most room, and an interrupted copy carries on by itself. With Tailscale on the NAS and the PC, the
same connection also works away from home.

### Live TV

Tunarr makes TV channels out of videos you have, on a NAS or a PC. Atlas shows what is on them and plays them.

- **On the NAS**, Atlas finds a Tunarr that runs beside it or beside Jellyfin by itself. If yours is somewhere else, type
  its address on Atlas's page under Settings, Live TV. Tunarr has no sign-in of its own; through Atlas only people who are
  signed in can watch, and Jellyfin's switch for live TV counts for each of them.
- **On a PC** connected to that NAS there is nothing to set up. Without a NAS, type Tunarr's address in Settings, Live TV.

**Live TV** then appears next to Anime, and only while there are channels. A channel nobody was watching takes up to half a
minute to start. One that stops is started again by itself for about a minute. What you watch there isn't remembered.

### VPN

Open **Settings**, then **VPN**, and choose yours. NordVPN only needs the service credentials from your Nord Account. For
Proton VPN, Mullvad, Surfshark, Private Internet Access, Windscribe, AirVPN, IVPN and any other VPN, get its WireGuard
(`.conf`) or OpenVPN (`.ovpn`) file and give it to Atlas. Windows asks for permission once.

Only downloads and searches go through that VPN. Everything else on the PC keeps its normal connection and name lookups,
and the VPN's own app isn't needed. Atlas turns it on when you get something and off when it is done. While it is off,
downloads stop; they never use the home connection.

If you want your VPN on for everything, choose **Or for the whole PC** on the same page. Atlas then uses your VPN's own
app: it turns it on when it is off, and never turns it off.

Free plans rarely work for this. Proton VPN's blocks torrents, and Windscribe and PrivadoVPN only give files to paying
customers.

If you haven't set one up, Atlas uses the app of NordVPN, Mullvad, Private Internet Access, ExpressVPN or Windscribe when
it is installed. With any other VPN app, Atlas waits until you connect it. A connection you made yourself is never ended.

## Build

```powershell
powershell -ExecutionPolicy Bypass -File native\package\build.ps1
```

The app is in [native](native), the guided setup in [internal](internal). The older version is described in
[docs/atlas-1.md](docs/atlas-1.md).

Every file says at its top what it is for. These are good places to start reading:

| | |
|---|---|
| [native/src/app.rs](native/src/app.rs) | the window's state. What it does is in [app](native/src/app): playing, moving between pages, the mouse and keys |
| [native/src/page.rs](native/src/page.rs) | how the pages look, each in its own file in [page](native/src/page) |
| [native/src/get](native/src/get/mod.rs) | getting a title, shared with the NAS: asking for it, following it, cancelling it |
| [native/src/tunarr.rs](native/src/tunarr.rs) | the TV channels and what is on, shared with the NAS |
| [server](server/src/main.rs) | the version for a NAS, and its web page |

`cargo fmt` lays out the code, at most 120 wide. `cargo test` in `native` and in `server` tests both versions, and
`node --test test/*.test.js` the NAS's page.

## Credits

[mpv](https://mpv.io) and [FFmpeg](https://ffmpeg.org) play the videos. Descriptions come from
[TVmaze](https://www.tvmaze.com) (CC BY-SA) and [Cinemeta](https://www.stremio.com), episode lengths from the list [Sonarr](https://sonarr.tv) goes by.
[Anime4K](https://github.com/bloc97/Anime4K) (MIT) sharpens drawn pictures. Atlas is licensed under the
[GPL-3.0](LICENSE).

# Atlas

Your films and shows on your PC, in one small app: find something, get it, watch it.

- **Nothing to set up to watch.** Choose the folder your videos are in, and Atlas finds the pictures, descriptions
  and episodes by itself. The files stay where they are and keep their names.
- **Light.** One native window without a browser inside. It uses no processor time while you do nothing, and nothing
  keeps running after you close it.
- **Suggestions** from what you watch, and more of them for as long as you scroll. What you don't have yet is greyed out,
  one click away.
- **Previews and descriptions** before you decide.
- **A smooth player** (mpv) with a small window that stays on top when you minimize, and sharper pictures for videos
  that are smaller than your screen. Resting the mouse on the timeline shows a picture of that moment.
- **Everything a player needs**: subtitles with their size and timing, your own subtitle files, speed, skipping ten seconds
  or the intro, and a choice of how videos are sharpened. Subtitles stay on, or off, for everything once you choose.
- **Downloads only when you ask.** Atlas opens the programs it needs, connects your VPN, and closes both again when it
  is done. It asks before it interrupts anything.
- **Your resolution.** Pick Auto, 4K, 1080p or 720p under Get. Atlas remembers it for the next title.
- **A queue.** When nobody has a title yet, Atlas keeps it and looks again by itself while it is open.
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

### VPN

NordVPN, Mullvad, Private Internet Access, ExpressVPN and Windscribe are connected and disconnected by Atlas. With any
other VPN, Atlas waits until you connect it. A connection you made yourself is never ended.

NordVPN's own app can slow down or reroute the whole PC. Atlas can use a private tunnel instead: only qBittorrent and
Prowlarr's searches go through it, and everything else keeps its normal connection and name lookups. It needs
[OpenVPN](https://openvpn.net/community-downloads/) and the files in `native/package/tunnel`. Run `install.ps1` once as
administrator, then `login.ps1` with the service credentials from your Nord Account. If the tunnel is closed, downloads
and searches stop; they never use the home connection.

## Build

```powershell
powershell -ExecutionPolicy Bypass -File native\package\build.ps1
```

The app is in [native](native), the guided setup in [internal](internal). The older version is described in
[docs/atlas-1.md](docs/atlas-1.md).

## Credits

[mpv](https://mpv.io) and [FFmpeg](https://ffmpeg.org) play the videos. Descriptions come from
[TVmaze](https://www.tvmaze.com) (CC BY-SA) and [Cinemeta](https://www.stremio.com).
[Anime4K](https://github.com/bloc97/Anime4K) (MIT) sharpens drawn pictures. Atlas is licensed under the
[GPL-3.0](LICENSE).

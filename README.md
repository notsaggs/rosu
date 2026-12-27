# ROSU

<img src="docs/icon.png" width="96" align="right" alt="">

Rust + osu!: a small osu!mania player that floats on your Windows desktop. It is see-through,
stays on top and takes as much or as little of the screen as you give it, so you can play a song
during a call without opening a full-screen game.

![The window at several sizes](docs/window.jpg)

## Download

Get `ROSU.exe` from the [latest release](https://github.com/notsaggs/rosu/releases/latest) and run
it: there is nothing to install. It needs 64-bit Windows 10 or 11. The file is not signed, so
Windows may ask before it opens the first time.

## What it does

- **Plays your osu! library.** It finds the osu! folder by itself and only reads it. You can also
  drop `.osz` files on the window.
- **Uses your osu! skins.** Mania skins with their `skin.ini`, or `.osk` files dropped on the
  window. Four skins are built in: Aura, Glass, Rings and Arrow. The first three take their colours
  from the cover of the song.
- **Any size.** Drag an edge or a corner. A small window shows only the song, a tall one adds the
  list, a wide one puts it beside.
- **Two full-screen styles.** Dock puts the covers along the bottom, Blades brings slanted cards in
  from the right. Press F11 to switch; choose the style in Settings.
- **Settings beside the game.** A thin line of light floats next to the window. Move the mouse to it
  and it opens into Settings, Mods and Skins, always beside the game and never on top of it. While
  a song runs the line almost disappears. In full screen the menu takes the place of the songs.
- **Mods.** Any speed from 0.5x to 2x without changing the pitch, Hidden, Fade in, Hard rock, Sudden
  death, Easy, Never fail, Mirror, Random and Autoplay.
- **Only the hit sounds you want.** Notes play your skin's plain hit. The sounds that come with maps
  can be turned on in Settings.
- **The frame rate you want.** As many frames as your screen shows, 60 to save power, 240, or no
  limit for the least delay. Hits are timed when the key arrives, whatever the frame rate.
- **osu!'s rules.** Timing windows, long notes, health, score and scroll speed follow osu!stable.
- **Portable.** One file of about 4 MB. Settings and scores are kept in a `data` folder beside it.
- **Shows in Discord.** If Discord is open, your friends see the song, its cover and your mods. Turn
  it off with "Show in Discord" in Settings.
- **Offline.** No account and no updates to wait for. ROSU itself sends nothing over the internet;
  only the Discord app on your PC is told what you play, and only while that option is on.

| Dock | Settings in Dock |
| --- | --- |
| ![Dock](docs/dock.jpg) | ![Settings in Dock](docs/dock-settings.jpg) |

![Blades](docs/blades.jpg)

## Keys

| Key | Action |
| --- | --- |
| D F J K | Play 4K maps; change them in Settings for every key count |
| ↑ ↓ | Previous or next song |
| ← → | Easier or harder (in Dock, the arrows swap roles) |
| Enter | Play |
| Click the search box, then type | Search |
| Esc | Pause, go back, clear the search |
| Left Shift, held | Restart the song; choose another key in Settings |
| Tab | Restart at once |
| Space | Skip the intro |
| Mouse wheel while playing | Opacity |
| F1 | Settings |
| F2 | Random song |
| F3 F4 | Scroll speed |
| F5 | Look for new songs |
| F6 | Mods |
| F11 | Window or full screen |
| Ctrl+Alt+O | Hide or show from anywhere |

Keys only reach the game while its window is active. Click another window and the song pauses.

## Build

You need Rust and Windows 10 or 11.

```
cargo build --release
```

`rosu --snapshot play out.png song=<search> skin=Aura at=30` draws a screen to an image without
opening a window.

## Credits

The gameplay follows the behaviour of [osu!](https://github.com/ppy/osu), whose code is open source
under the MIT licence. ROSU is a separate fan project: it is not made, endorsed or supported by osu! or ppy.
Star ratings come from [rosu-pp](https://github.com/MaxOhn/rosu-pp). Songs, covers and skins belong
to their authors.

## Support

If you enjoy it, you can [support me on Ko-fi](https://ko-fi.com/notsag).

## Licence

MIT, see [LICENSE](LICENSE).

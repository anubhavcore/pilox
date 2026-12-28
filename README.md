<p align="center"><img src="assets/logo/pilox.svg" width="112" alt="Pilox's logo: a glass cat"></p>

<h1 align="center">Pilox</h1>

<p align="center">A small glass island at the top of your Windows 11 screen.<br>
Music, reminders, files, clipboard and your phone, one glance away.</p>

![A desktop with Pilox: the island with the cat Mochi at the top, glass widgets for the clock, the song, the calendar and the sound on the left](docs/images/glass.jpg)

Pilox stays out of the way until something happens, then shows it: the song that is playing, a reminder that is
due, your headphones' battery. Click it, and it opens into a panel with the things you use all day.

It is free and open source (GPL-3.0). No account, no ads, no tracking.

## What it does

| Music | Controls | Focus |
|---|---|---|
| ![The Music tab](docs/images/music.jpg) | ![The Controls tab](docs/images/controls.jpg) | ![The Focus tab](docs/images/focus.jpg) |

- **Music:** cover, title, controls and moving bars for whatever plays, with lyrics if you want them.
- **Clipboard history** that stays on your PC.
- **A shelf for files:** drop them in, drag them out later.
- **Reminders in plain words:** `in 20m`, `at 5pm`, `tomorrow 9:00 call Sam`.
- **Quick controls:** volume, brightness, Wi-Fi, Bluetooth, power mode, microphone.
- **Screen tools:** screenshot, region snip, colour picker and screen recording.
- **Desktop widgets:** clock, world time, weather, battery, calendar, focus timer, reminders, photo, system stats,
  now playing and a music visualiser.
- **Your phone as a remote:** trackpad, keyboard, live screen, sound, files and apps, in the phone's browser.
- **A dock** in place of the Windows taskbar, and picture or video wallpapers. Both are off until you choose them.
- **For developers:** see what Claude Code and Codex are doing, and allow or deny what they ask for.
- **Mochi**, a cat who lives in the island, puts on headphones when music plays and falls asleep when you leave. You
  can switch Mochi off.

## Make it yours

Widgets come in clear glass, black, white and pink, and snap to a grid so that they always line up.

| Black | White and pink |
|---|---|
| ![Black widgets](docs/images/widgets-dark.jpg) | ![White and pink widgets](docs/images/widgets-light.jpg) |

The island has ten themes. Liquid Glass is the first; here are six of the others.

| Clear | Black | Tide |
|---|---|---|
| ![The theme Clear](docs/images/theme-clear.jpg) | ![The theme Black](docs/images/theme-black.jpg) | ![The theme Tide](docs/images/theme-tide.jpg) |
| **Dusk** | **Ember** | **Sakura** |
| ![The theme Dusk](docs/images/theme-dusk.jpg) | ![The theme Ember](docs/images/theme-ember.jpg) | ![The theme Sakura](docs/images/theme-sakura.jpg) |

## Install

You need a 64-bit PC with Windows 11.

1. Download `PiloxSetup.exe` from [Releases](../../releases).
2. Start it. It installs Pilox for you alone and needs no administrator rights.
3. Move the pointer to the middle of the screen's top edge. The island appears; click it.

The download is not signed, so Windows SmartScreen may warn you about it. If you would rather not trust a file from
the internet, [build it yourself](#build-it-yourself).

To remove Pilox, use Windows' Settings › Apps. It asks whether to keep your settings.

The setup also runs on Windows 10 (version 2004 or later), without the glass and without the phone remote. Nobody has
tested Pilox there.

## Shortcuts

| Keys | What they do |
|---|---|
| `Ctrl+Alt+N` | open or close the island |
| `Ctrl+Alt+H` | hide or show it |
| `Ctrl+Alt+P` | play or pause |
| `Ctrl+Alt+M` | mute or unmute the microphone |
| `Ctrl+Alt+S` | snip a region |
| `Ctrl+Alt+C` | pick a colour |

If your keyboard types a character with one of these, Pilox adds Shift or the Windows key to it. Settings shows the
keys in use, and you can switch them all off there.

Everything else is behind the gear in the island, or a right-click on the tray icon.

![The Settings window](docs/images/settings.jpg)

## Light

Pilox is a native Windows program written in Rust, and it does no work while nothing changes. At rest, on one
Windows 11 PC on 28 December 2026:

| | Measured |
|---|---|
| Processor time in 10 seconds | 0 ms |
| Memory in use (working set) | 21 MB |
| Private memory | 8 MB |
| Size of the download | 5 MB |

Heavy features need more while they run, such as mirroring your screen to the phone or a video wallpaper.
`scripts\measure.ps1` shows the numbers for your own PC.

## Private

What Pilox knows stays on your PC, in `%AppData%\Pilox`. These features use the network, and each is off until you
switch it on:

| Feature | What is sent | To whom |
|---|---|---|
| Lyrics | artist, title and length of the song | lrclib.net |
| Weather | the coordinates you entered, rounded to about 1 km | open-meteo.com |
| Calendar | a request for the calendar address you pasted | your calendar's provider |
| Web panels | what any browser would send | the sites you add |
| Phone remote | screen, sound and files, as you use them | your own phone, on your home network |
| OBS | commands to OBS | OBS on the same PC |

Passwords that a password manager marks as private are never kept in the clipboard history.

### The phone remote

Settings › Remote shows a code for your phone's camera. Your PC asks before it lets a new phone in. Each phone then gets
a key of its own, and you can remove one phone without touching the others.

The connection is encrypted, so somebody who listens on the Wi-Fi learns only when and how much is sent. **Use it only
on Wi-Fi you trust, all the same.** Pilox listens only on your own network, not on the internet, and by default it stays off on
a network that Windows calls public. But your phone loads the remote's page over plain HTTP, so somebody who is on the same
Wi-Fi and can change its traffic could swap that page for their own. How it works is in
[ARCHITECTURE.md](docs/ARCHITECTURE.md), section 9.4.

### Claude Code and Codex

Pilox sees them only after you press Connect in Settings › AI Agents. That adds an entry to their own settings, and
Disconnect removes it. Codex runs the new entry only after you have trusted it once with `/hooks`.

## Good to know

- With the real glass on, the island does not appear in screenshots and recordings.
- The Notifications tab may not work in the download. Windows reports new notifications only to packaged apps, and
  the download is not one.
- The frame rate in games shows only where Windows allows it.
- Pilox cannot draw over a game in exclusive full screen.

## Build it yourself

You need [Rust](https://rustup.rs) and nothing else. If its installer offers Visual Studio's build tools, you can skip
them. In the project's folder:

```powershell
rustup set default-host x86_64-pc-windows-gnu
powershell -ExecutionPolicy Bypass -File scripts\dlltool.ps1
cargo build --release
```

The first line makes the GNU version of Rust your default, for other projects too. To go back later, run
`rustup set default-host x86_64-pc-windows-msvc`. The second line is needed once per PC.

You get `target\release\pilox.exe`. It needs the `WebView2Loader.dll` beside it only for web panels. To make the
one-file installer:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

## Change it

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
```

`scripts\verify.ps1` is the full check. It opens and closes Pilox on your screen again and again, so leave the mouse
and keyboard alone until it is done.

| Where | What |
|---|---|
| `src/app`, `src/modules` | what Pilox does, one folder per feature |
| `src/render` | how it looks and moves |
| `src/platform` | everything that talks to Windows |
| `assets/remote` | the page your phone opens |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | how it is built, and why |
| [docs/UI_SPEC.md](docs/UI_SPEC.md) | every view, its sizes and its motion |
| [docs/RULES.md](docs/RULES.md) | what every change keeps to, such as the limits for memory and processor time |

## Licence

Pilox is free software under the [GNU General Public License, version 3](LICENSE). You may use, share and change it.
If you pass it on, pass on the source code under the same licence. It comes without any warranty.

[NOTICE.md](NOTICE.md) lists the parts that others made and their licences.

Claude Code is a product of Anthropic and Codex one of OpenAI. Windows is a trademark of Microsoft. Pilox is not made
or endorsed by any of them.

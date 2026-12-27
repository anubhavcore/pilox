# Store listing (copy these into Partner Center)

**Name:** Pilox

**Short description**
An island at the top of your screen: music, calls, files, clipboard, reminders and your phone, one glance away.

**Description**

Pilox puts a small glass island at the top of your screen. It stays out of the way until something happens,
then shows it: the song that is playing, a meeting that starts, a due reminder, your headphones'
battery. Click it, and it opens into a panel with the things you use all day.

• Music: cover, title, controls and moving bars for whatever plays, with optional lyrics
• Clipboard history that stays on your PC
• A shelf for files: drop them in, drag them out later
• Reminders in plain words: "in 20m", "at 5pm", "tomorrow 9:00 call Sam"
• Quick controls: volume, brightness, Wi-Fi, Bluetooth, power mode, microphone
• Screenshot, region snip, colour picker and screen recording
• Desktop widgets: clock, weather, battery, calendar, focus timer, photos, system stats and more
• Your phone as a remote: open a page in its browser, no app to install
• A desktop dock of its own, and picture or video wallpapers
• For developers: see what Claude Code and Codex are doing, and answer their requests

Light by design: a native Windows program written in Rust, no work at all while nothing changes, and nothing in the
way of your games and films.

Free and open source (GPL-3.0).

Private by design: no account, no ads, no tracking. Everything that uses the internet is off until you
switch it on.

Claude Code and Codex are products of Anthropic and OpenAI. Pilox is not made or endorsed by them.

**What to say about limits** (Store rule 10.1.1 asks for them)
Needs Windows 11. While the real glass is on, the island does not appear in screenshots and recordings. The
frame rate in games shows only where Windows allows it. Night Light opens Windows' own page.

**Search terms:** island, notch, dock, widgets, clipboard, media controls, launcher

**Category:** Utilities & tools

**Why the package asks for its capabilities** (Submission options)
- runFullTrust: Pilox is a Win32 program written in Rust. It draws an overlay window and uses Win32 calls for
  media, audio, the shell and screen capture, which have no equivalent inside the app container.
- userNotificationListener: the Notifications tab lists the notifications of other apps. Windows asks the user
  first; nothing is stored or sent.

**Notes for certification**
No account is needed. Start Pilox and move the pointer to the top centre of the screen: the island appears; a
click opens it. Everything else is reached from its tabs and the gear. The dock (Settings › Desktop) is off by
default; while it is on it hides the Windows taskbar at the user's request and gives it back when it is switched
off, when Pilox ends, and also when Pilox is ended by force. The phone remote (Settings › Remote) is off by
default, encrypted, and answers only paired phones on the local network.

**Pictures:** `listing-icon-1080.png` (app icon, 1:1), and at least one screenshot of 1366 x 768 or larger.

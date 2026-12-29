# Pilox — UI specification

What the island looks like and how each view is laid out. Pilox uses its own name, its own icon
glyph choices (Segoe Fluent Icons), the system font and its own colour tables. Never copy another
app's artwork, wordmark or fonts.

All sizes are DIPs. The reference machine runs at 150 % (144 DPI), so 1 DIP = 1.5 physical px.

## 1. What we are measured against

The budgets in `RULES.md` section 1.

## 2. Shape

| State | Width | Height | Bottom radius | Notes |
|---|---|---|---|---|
| Compact | content, from 76 | 36 | 18 | resting pill: the clock alone is 76, with artwork and bars 138 |
| Peek | Compact + 16 | 40 | 20 | pointer over the pill |
| Expanded | 420 | 208 | 28 | card; height may grow per view up to 300 |
| Alert | content, 120 to 360 | 44, a permission card up to 159 | 22 | transient HUD / notification, permission card, event card |
| Game strip | 360 | 28 | 14 | slim telemetry |

* **Widths follow the content** (2026-12-23): `Content::rest_width` and `alert_width` measure what
  the pill shows, `App::fit_pill` hands them to the shape springs whenever it changes (changes
  under 2 DIP are ignored). A glyph beside the clock (REC dot, moon, agent ring) opens its room on
  a spring, so the clock glides aside.
* **Corner curve.** Where the radius is half the height (Compact, Peek, Alert, Game strip) the
  rounded ends are true circular arcs, so the pill is a capsule. The Expanded card's corners are
  an n = 3 squircle spanning 1.42 × radius along each edge (continuous curvature; it meets the
  circle of that radius at 45°). The corners use the circle until `height ≥ 3.2 × radius`
  (where the squircle fits unclamped) and the squircle from there; at that switch both curves
  have the same radius and lie within 0.02 × radius of each other (0.4 DIP, under one physical
  pixel), so the morph shows no pop. A squircle clamped to half the pill height is not used: it
  reads as a boxy rounded rectangle.
* **Notch mode** (default, matches the reference): the top edge sits on the monitor's top edge,
  top corners are square, and each top corner has a concave "ear" of radius 10 that flares
  outward into the bezel line, so the card looks poured from the edge. Bottom corners use the
  radius above and the corner curve rule.
* **Floating mode:** 8 DIP gap below the edge, all four corners rounded, no ears.
* Outline stroke (the specular edge): 1 DIP inside the edge on every free edge including the
  ear arcs; none along the monitor edge in Notch mode. Its colour is the theme's top edge
  colour on the ears / top corners, fades down the sides to the bottom edge colour, and stays
  at that along the bottom corners and bottom edge (Liquid Glass: white 36 % → 5 %). Glass
  themes add a faint inner shadow ring just inside it (black 14 %, 2.5 DIP). Shadow as
  ARCHITECTURE §8.1.
* Body, glass themes: no body layer; the tint inside the material carries the darkening
  (Liquid Glass `#0B0B0D` at 60 %), so the blurred, saturated desktop shows through. One top
  sheen: at most 8 % white at the top edge, fading to 0 by 35 % of the height (Liquid Glass,
  Clear and the tinted glass 8 %, Dark and Acrylic 4 %, solid themes none).
* Glass edge band (rim): a sharper, channel-split backdrop along the free edges,
  min(10, 0.14 × shorter side) DIP wide, 14 % at the edge and fading inwards, so it reads as a
  faint chromatic glint under the stroke, not a bevel.
* Real glass (default, 2026-12-23): the desktop itself, bent at the edges, replaces the blurred
  backdrop, rim and stroke above in every state but the game strip (ARCHITECTURE §8.1). Tiles are
  white 13 % without outlines in every view.
* Theme switch: colours and the material cross-fade over 200 ms (instant at start-up and with
  Windows animations off). ARCHITECTURE §8.1.

Hover opens the card after the pointer **rests** on the pill for 120 ms (not on first contact);
leaving the card closes it after 250 ms, so crossing the pill on the way to a browser tab does
not open it. A click opens immediately. Both delays are one-shot timers created on enter/leave
and cancelled on the opposite event; nothing polls.

## 3. Expanded card anatomy

```
┌──────────────────────────────────────────────────────────────┐  ← monitor top edge
│   ♫   ◍   ♪   >_   ▭   ▤   ▦   ≡   ⠿   ▯   ◠  │  ⚙           │  tab strip, 32 high
│   ·                                                          │  active dot under the icon
│ ┌──────────────────────────────────────────────────────────┐ │
│ │                        view area                         │ │  12 padding all round
│ └──────────────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────┘
```

**Tab strip.** Icons 16 DIP, pitch 25 DIP, centred as a group, top padding 8. Inactive icons
white 55 %, hovered 85 %, active 100 %. Icons are one stroked line set (`render/icons.rs`):
a 24-unit design grid whose 20-unit live area maps onto the 16 DIP box, a uniform 1.6 DIP
stroke in the text colour, round caps and joins, no fill; circles reach the full live area,
squares stop short of it, so all carry the same weight. Active marker: a 3 DIP dot in the
theme accent, 5 DIP below the icon, moving between tabs on the `MAGNET` spring. A 1×14 DIP
divider (white 20 %) separates the last module tab from Settings. Order:

| # | Tab | Module | # | Tab | Module |
|---|---|---|---|---|---|
| 1 | Music | 1 media | 7 | Widgets | 11 |
| 2 | Web | 13 web drawer | 8 | Controls | 8 quick controls |
| 3 | Notifications | 12 | 9 | Launcher | 14 app launcher |
| 4 | Agents | 2 | 10 | Deck / phone | 4 |
| 5 | Shelf | 3 | 11 | Stream / calls | 9, 7 |
| 6 | Clipboard | 5 | 12 | Settings | — (after the divider) |

A tab whose module is not built yet is not shown; the strip re-centres (Phase 3: Music, the
divider, Settings; Phase 4: Music, Notifications, Controls, the divider, Settings; Phase 7
adds Web after Music and Stream after Controls: nine tabs and the divider). Keyboard: with the card
open, `Ctrl+Alt+Left/Right` moves between tabs (registered only while the card is open).

**Tile.** The repeated container inside every view: radius 14, fill white 6 %, hover white 10 %,
"on" state fill = accent at 30 % with a filled accent circle behind the icon. Title 13 DIP
semibold white 92 %, subtitle 12 DIP white 55 %. Gap between tiles 8.

**Type.** Bahnschrift (2026-12-26; it comes with Windows; Segoe UI Variable Text if it was removed).
Ticking numerals tabular. Sizes: 11 caption, 12 secondary, 13 body, 15 title, 28–34 hero numerals.
Every line has Segoe UI Variable's box, 1.33 em with the baseline at 1.079 (`text.rs` `ui_line_box`),
which the views were placed with: Bahnschrift's own is 1.0 em and would set text 0.12 em higher.

**Accent.** One accent colour per theme (Tide `#7CC8FF`, Dusk `#C3A6FF`, Ember `#FFB38A`, the
other themes `#FFFFFF`). The media view overrides it with the album colour.

**Contrast.** Body text ≥ 4.5:1 and secondary text ≥ 3:1 on every theme over both a white and
a black backdrop (unit test in `render/theme.rs`).

## 4. Views

**Music** (height 150). Artwork 64×64 radius 12 at the left with a 20 DIP source-app badge on its
bottom-right corner. Title 15 semibold on the first line, artist 12 below. Transport at the right:
previous, play/pause (28 DIP glyph), next. Full-width scrubber below: 3 DIP track white 18 %,
played part in the accent, 4×14 DIP thumb. Under it: elapsed at the left, remaining (negative) at
the right, a volume glyph and a 90 DIP volume bar in the centre. No theme button (themes change
from the tray menu and the Settings tile). Lyrics, when enabled, replace the title block's second line and scroll
one line at a time.
As built (Phase 3, hardened before Phase 4): transport glyphs are the filled Segoe Fluent set
(BackSolidBold `F8AC`, ForwardSolidBold `F8AD`, PlaySolid `F5B0`, PauseBold `F8AE`) at one
optical size, previous/next 17 DIP and play/pause 20 DIP (the outlined 28 DIP pause of the first
build outweighed its neighbours). The source-app badge is 20 DIP, radius 5, inset so it overhangs
the artwork corner by 3 DIP; it is the session app's shell icon decoded at the badge's pixel size
and hidden when the app cannot be resolved. The volume row (12 DIP speaker glyph, mute glyph when
muted, 90 DIP bar, centred between the time labels) drives the default render endpoint; it is
hidden without a render endpoint and follows the pointer while dragged. With no session the view shows "Nothing playing". The accent is the album colour. Compact pill with a session: 24 DIP artwork thumb
(radius 6) at the left, the clock in the middle, six 3 DIP waveform bars at the right. A track
change while the pill rests shows the Alert shape (300×44) with the new title for 3 s.

**Web** (height 208). Grid of site tiles 3 per row, each 124×44: site icon 28 DIP radius 8, name
13 semibold, host 12 secondary, tile tinted with the site's dominant icon colour at 22 %. Last
cell is "Add a site": dashed 1 DIP outline, plus glyph. Hint line at the bottom, 12 secondary.
As built (Phase 7): no favicon is fetched (a network request per site); the 28 DIP icon is a
monogram (the name's first letter, 14 semibold) on a rounded square in a colour picked from the
host from a muted 8-colour palette, the tile tinted with it at 22 %. At most five sites (two rows
with the add cell; settings.json `web.sites`). "Add a site" turns the hint line into a 30 DIP
URL field ("Type a site · Enter adds it · Esc cancels"; https:// is added when no scheme is
typed; only http(s) with a plausible host is kept). Right-click removes a site. A click on a
site turns the card into the **drawer header**: the island takes a 440 x 40 shape (radius 20)
showing a globe glyph, the site name (13 semibold) and a close glyph (12 DIP, secondary) in the
shared alert fade; once the spring has settled, the drawer window appears once, at its final
size, 8 DIP below it: 440 DIP wide, up to 600 high (clamped to the work area), DWM rounded
corners and the transient-window (Acrylic) backdrop, which shows while the page loads (the web
view's default background is transparent). A click on the header (or Ctrl+Alt+N) closes it.
Without the WebView2 runtime the Web tab's hint reads "WebView2 runtime is not installed".

**Stream / calls** (height 268 since Step 3a: a top row of two wide tiles, Screenshot and Region, above the Phase 7 grid of) six tiles in the Controls tile grammar, 3 x 2
(126.7 x 52, icon circle 26 DIP, name 13 semibold, state 12 secondary): OBS (link state; a click
switches the obs-websocket link on or off), Recording ("REC 12:34", "Paused 12:34", "Not
recording"), Streaming ("LIVE 1:02:33", "Offline"), Chat (opens / closes the chat drawer: a
movable, resizable tool window with a caption, 360 x 640 DIP at the right of the work area, same
backdrop), Export (Media Encoder export: watch, written size, Done / Failed), Call (the mic
module's call timer). "On" tiles use the accent at 30 %; a running recording or stream uses the
REC red `#FF453A` at 30 % with a filled red circle. Hint line 12 secondary at the bottom.

**REC / LIVE pill** (as built Phase 7): while OBS records or streams, the resting pill's clock
label shows "REC 12:34" or "LIVE 1:02:33" (the stream wins; the label must fit the 200 DIP pill
beside the artwork thumb and the waveform) with an 8 DIP REC-red dot 6 DIP to its left, centred
as one group; the dot is at 45 % while the recording is paused. The label is redrawn by a
one-shot aligned to the next whole second of the shown time, only while the pill or the Stream
tab shows. Not shown over the game strip.

**Notifications / Agents** (height 208, scrolls; as built Notifications shows the 3 newest rows,
and while the listener is unavailable a centred three-line "needs setup" state with the probe;
as built Phase 9.1, that state is one title line, one short line and a white 236 x 30 pill
button "Open notification settings" with a gear glyph: "Notifications aren't connected yet" /
"The Store version of Pilox can show them here." without package identity (ms-settings:
notifications), "Notification access is off" when denied (privacy-notifications); the probe
result goes to pilox.log only). Rows 44 high, full width, tile style: 28 DIP app
icon radius 8, title 13 semibold, source 12 secondary, relative time right-aligned 12 secondary.
Agent rows add a state chip (Thinking, Running `<tool>`, Needs approval, Needs input, Done);
"needs" states use the accent and pulse once.
As built (Phase 8), Agents (tab 4, glyph `E99A`): the three newest sessions as rows (title: the
working folder's last name; source: "Claude Code · 12 s"; the chip at the right, 24 high, accent
30 % for "needs" states, no pulse). A row click brings the agent's window forward. A "needs"
state also shows a 4 s alert ("Claude Code needs approval · pilox"); a click on it focuses the
window. As built Step 4 (card height 286): three compact agent rows always at the top (Claude Code,
Codex, Antigravity: name, status text "Connected" / "Not connected" / an error, a 96 x 24
Connect / Disconnect pill; Antigravity is status only, no pill), then the three newest sessions
(rows 44). Connect merges Pilox's hook entries into `~/.claude/settings.json` / the `notify` line
into `~/.codex/config.toml` (atomic, one-time `.pilox-bak`); Disconnect removes only Pilox's.
A session turning Done shows a 4 s "Claude Code finished · pilox" notice.
Progress (2026-12-23): rows are 48 high with a 3 DIP bar along the bottom: the agent's own steps
("Claude Code · 3 of 7 · 4 min"), or a moving piece when it keeps no list. The resting pill shows the
newest working agent as a 14 DIP ring left of the clock. While the tab shows a working agent its
times move once a second.

**Mochi** (2026-12-23, round 3): the pet always stands in the middle of the resting pill, and what
runs stands beside it. Nothing running: the pet alone, 76 DIP wide. Music: artwork left, bars right.
REC, LIVE or Focus: dot or moon at the left end, the running time at the right end. An agent at
work: its ring left, the clock right. Music with a running time: artwork left, glyph and time right.
MIRROR: the badge right. Both sides get the wider side's room plus 16 DIP of air to the pet (its
notes and props float there), and content fades in as the pill springs open. Lyrics stay out of the
pill while the pet is on. Alerts take the pill as usual. Resting on the pet opens the card after a
further 450 ms; a click before that pokes it.
Mochi is a rig of 33 layers (`scripts/mochi_rig.py`) that travel on springs; the eyes follow the
pointer over the pill. Moods, strongest first: a file dragged over (arms up), an agent waiting (waves,
"!"), something failed (tear, 5.5 s), charger plugged in (bolt), headphones or a drop, an agent or
Focus done (starry hop), a call (headphones, talks), an agent running a tool (types on a laptop),
thinking ("?"), Focus or recording (stern brows), battery under 20 % (heavy lids), music (headphones,
notes), nobody at the PC for 5 minutes (asleep, z), 23:00 to 5:00 (drowsy), calm (blinks, looks
around, twitches an ear). The minute tick of the clock reads the last two; there is no timer for them.

**Buttons** (2026-12-23, `render/button.rs`): capsules in three heights, 24 (rows, alerts), 28 (chips,
steppers, round buttons, fields) and 34 (a view's main action), filled a step brighter than a tile;
the main action wears the accent. The button or tile under the pointer gets a 120 ms highlight,
stronger and 1 DIP smaller while pressed, dark on light fills. Every view's content starts at 38 DIP.

**Alert glyphs** say what a text is about: done, question, bell, copy, camera, phone, info, warning,
headphones, charging, calendar. Headphones that connect show their name and battery ("WH-1000XM5 · 80%"),
the charger the level.

**Agent limits** (2026-12-23): a connected agent's row shows its tightest usage limit ("62% of 5 h ·
until 15:06") over a 3 DIP meter, red from 90 %; 80 % and 95 % are said once per span on the pill.

**Calendar** (2026-12-23): 5 minutes before an event with a meeting link the permission card's shape
shows its title, "in 5 min", Later and Join (20 s); Later, or no answer, brings it back at its start.
Events without a link are a plain alert. The Widgets tab's date line shows the next one.

**Drop zones** (2026-12-23): while Remote runs, a file dragged over the card finds two halves, "Keep on
the shelf" and "Send to phone".

**Long texts** end in an ellipsis inside their room (`TextItem::set`).

**Deck / phone** (as built Phase 8, tab 10, glyph `E8EA`, height 208): a 132 DIP square at the
left, white with the page address's QR code (whole-pixel modules, 4-module quiet zone) while the
Deck is on, a tile with a phone glyph while it is off; at the right six tiles in the Controls
grammar, 2 x 3 (Deck on/off, Address, Phone connected, the last file received, Shelf sharing,
"Saves to Downloads\Pilox"); a hint line below. The phone page (assets/deck/index.html) is one
dark page with four tabs: Trackpad, Remote, Apps (the owner's launcher list), Files (send to the
PC, download what the owner shared from the shelf).
As built (Phase 9.1): the owner's start binds the active network's LAN address when that network
is Private (or a domain), picked by INetworkListManager (the network with IPv4 internet, else a
Private one) and encoded in the QR code; a typed address in settings still wins; scripted runs
bind the settings address (loopback). On a Public network, or none, the tiles give way to a
notice beside the panel: a title ("This network is Public" / "No network to share"), one line
("The Deck stays off on Public networks." / "Join your Wi-Fi, then try again.") and two 124 x 30
pills, "Network settings" (tile colour, opens ms-settings:network-status) and "Try again"
(white). The Address tile reads "Automatic" until the Deck is on. The QR code takes the most
compact mode and level M, boosted to Q when Q fits the same version.
Since Remote Phase 1 the QR code and the PIN page lead to Pilox Remote (below). The classic page
above was removed in Remote Phase 5A (2026-12-15) with its event stream and POST controls; its
AI Allow / Deny, Record, widget pins, ±10 s seek and Focus +5 min were not carried over (owner,
2026-12-15).

**Pilox Remote** (the phone app, Remote Phase 1, `assets/remote/`, after a design made
with Google Stitch, "Stitch" below). One page served at `/` with a manifest, a service worker (registered only on a
secure origin) and 192 / 512 icons (the logo, full bleed, so also maskable;
`scripts/app_icon.py`). Mobile first at 390 px,
content at most 448 px wide and centred; two columns from 700 px. **Sizes, names and the pairing page
changed on 2026-12-26: "Round 7", "The phone's page", at the end of this file goes before the px below.**
* Tokens: Stitch's light and dark sets as CSS variables on `<html data-theme>`, the dark
  canvas #0E1014 / cards #181B21 / hairline #262932 and the light canvas #F5F6F2 / white cards
  with a 1 px #EBECE7 border and a 1 px soft shadow; lime #B8D46A (active, volume, progress),
  sand #DFC191 (brightness), green live dot (#21C45D dark, #16A34A light), crimson only for
  Shutdown and mute. Corners 24 cards, 16 art and tiles, full pills; page margin 16, gaps 12.
  Type: the phone's system font (no web fonts), Stitch's sizes (title 16/22 600, label 13/18
  600, small 11/14 500, numbers 12/16 500), tabular figures everywhere. Icons: Material Icons
  paths inlined as an SVG sprite (Apache 2.0), nothing from the internet. Flat cards; blur
  only on the sticky header and the bottom bar. Motion: 100 ms ease-out state changes, 220 ms
  cubic-bezier(0.2, 0, 0, 1) view entry; none with reduced motion.
* Theme: follows the phone (`prefers-color-scheme`) until the owner picks one (the header's
  sun / moon button, or Auto / Light / Dark in the System tab's sheet); kept in the phone's
  storage; `theme-color` follows.
* Header (sticky, canvas at 90 % with blur): Home, Apps, Transfer: the status pill (dot +
  "Connected • <PC name>"), a CPU pill (the PC's processor use, sent every 2 s only while a
  phone shows Home, Apps or Transfer; "—" until the first reading; Remote Phase 5B), the
  theme button, and the ink Lock button (two taps within 4 s, like the classic Deck: the first
  turns it crimson with "Tap again to lock the PC"). Control: the Trackpad | Live Screen
  switch and a pill with the live dot and the measured round trip in ms. System: the status
  pill, a screen-time pill (today's screen time on the PC) and a gear that opens the Remote
  sheet (theme, PC, address, link, install state).
* Bottom bar: a floating capsule 16 px above the safe area, five equal cells (Home, Control,
  Apps, Transfer, System; icons home / cast-connected / tune / swap / chip), the open tab a
  lime-container pill with a filled icon. The tab is kept in the URL hash.
* Status dot: green live; sand breathing while connecting or reconnecting; crimson when off,
  unpaired or unreachable. Blocking states cover the page with one centred card and a Try
  again button: "This phone isn't paired" (it was removed on the PC; the button reads Pair again and opens
  the PIN page), "Pilox Remote is off" (the PC said bye off) and "Can't reach
  your PC" (three failed tries; it keeps retrying at 1, 2, 4, 8, 16, 30 s).
* Tabs (each ends with a live line: "Live · the PC sends this tab only while it is open",
  "Waiting for the PC…" or "Offline"):
  - Home (Remote Phase 2, every control live over `cmd`; a tapped control shows the tap until
    the PC's state agrees, at most 1.5 s, and a refusal or silence undoes it with a toast):
    - Now Playing: 64 px art from `/art?v=<gen>` (16 px corners, hairline, music-note fallback),
      a chip "<player> • Paused" (the player named from the session's app id: Spotify, Media
      Player, Edge, Chrome…), title 16/22, artist 11/14; a Lyrics chip (lime container while
      its sheet is open). The seek bar: a 6 px lime pill over a full-width invisible range
      (20 px touch band), a 14 px knob only while dragging; elapsed / total in tabular figures,
      moved by the phone's clock from the last state (one 1 s timer while Home is open,
      visible and something moves); a finger on the bar stops the clock painting it, release
      seeks (`media/seek-to <s>`) and resyncs at the target. Transport: 44 px previous / next,
      56 px lime play-pause; all disabled with "Nothing playing".
    - Volume / Brightness (two cards): a 36 px round (mute toggle for volume, crimson container
      while muted, "Muted" readout and a dimmed fill; a sun for brightness), the percentage,
      a 28 px pill (lime / sand) over an invisible range, and the label. Drags send at most one
      command in flight, 60 ms (volume) / 120 ms (brightness) apart, latest value wins, and the
      final value on release; the incoming state does not move the pill while a finger is on
      it. No brightness from the PC: the card dims, "Brightness · not on this display".
    - Pilox Island: "Pilox Island" / "Desktop Overlay"; a sideways-scrolling row of 28 px chips,
      one per island theme the PC lists (lime container = active); then 32 px pills Focus Mode
      (a Pilox session at the island's set length / end), Game-Gate (Off or back to the mode
      before Off, else Strip) and Hide Island (as Ctrl+Alt+H), lime when on.
    - Focus Timer (half card): label + timer icon, the 28 px time (the set length when idle, the
      countdown otherwise), a 36 px lime Start / Pause / Resume and a Reset (ends the session),
      the state at the right: Idle, Running, Paused or Break.
    - Next Reminder (half card): label + its time at the right ("18:30" today, "Tue 18:30"
      within the week, else the date; "Overdue" in a sand container), the text (2 lines), and
      a "Mark done" ring (lime with a check once tapped, the text struck through until the
      next reminder arrives). Empty: "All clear" / "Nothing pending".
    - Lyrics sheet (the shared bottom sheet): "Lyrics", the song, then the lines at 18/26 600,
      the current one in full ink, the rest dimmed, kept centred (unless a finger scrolled in
      the last 3 s); plain lyrics as static 15/22 text under a "Not synced" chip; otherwise one
      centred message: "Lyrics are off on your PC", "Nothing playing", "Finding lyrics…" or "No
      synced lyrics". The highlight runs on the phone's clock only while the sheet is open.
  - Control (Remote Phase 3): the header's switch (active segment lime, Stitch's primary) picks
    Trackpad or Live Screen; the pill beside it shows the measured round trip ("18 ms", a ping
    every 2 s while Control is open, 20 s elsewhere; "— ms" offline) and in Live Screen the
    frames drawn in the last second ("18 ms • 24 fps"; "— fps" before the first frame and while
    the PC's screen is still: the PC sends only changes). Sockets follow what is on screen:
    the trackpad's only in Trackpad, the picture's only in Live Screen; another tab, the other mode, a
    hidden or closed page or a PC that is off closes them (the PC stops capturing).
    - Trackpad: the dotted surface (height fills the screen between header and chips, 280..560)
      with corner grips, the 160 px dial ring with a 64 px hub and touch icon, "1-finger move •
      2-finger scroll", and a 32 px lime dot under the finger. `touch-action: none`; only touches
      that started on the pad count. One finger moves with acceleration (gain 1.1 slow .. 3.0
      flicked, smoothstep on speed) and keeps sub-pixel remainders; tap = left click; two-finger
      tap = right click; a touch within 280 ms and 40 px of a tap holds the left button (drag;
      lifting at once makes a double-click); two fingers scroll both ways, the content follows the
      fingers, and glide on after lifting (decay 0.94 per frame). Frames go once per display frame.
      Left Click / Right Click (56 high, 16 corners) press on touch and release on lift, lime
      container while held, so a thumb can hold one while another finger drags.
    - Live Screen: a 16:9 card (24 corners); frames drawn on a canvas at the phone's pixel
      density, fitted whole on black (touches on the bars do nothing). Badge top-left ("PC screen
      • Direct Touch" / "• Zoom & Pan", mono 11). Overlay bar at the bottom centre: mode (lime
      touch icon = Direct Touch; zoom icon = Zoom & Pan), quality pill (540p / 720p / 1080p, kept
      on the phone; shows the height actually received), zoom pill ("1×", "2×", "2.5×"…, lime
      container above 1×; a tap steps 1× → 2× → 3× → fit in 180 ms, about the last point a
      finger touched the picture), keyboard, phone speaker (headphones, lime while playing),
      PC speakers (only while the phone plays: speaker icon, crimson container with the muted
      icon while the PC's speakers are muted), full screen (the card fills the screen,
      landscape lock where allowed). The bar and badge fold into a 36 px corner button (bottom
      right) 3.5 s after the last use and as soon as a finger lands on the picture, so the PC's
      taskbar stays reachable. Direct Touch: tap = click (ripple), long press = right click,
      drag = left drag; two fingers: a gesture whose spread changes first (16 px, more than the
      fingers moved together) zooms 1..5x about the fingers on the phone only; one whose fingers
      move together (10 px) pans a zoomed picture first and scrolls the PC with what the
      picture's edge stops (at 1x it all scrolls); the finger left after a two-finger gesture
      does nothing. Zoom & Pan: pinch and pan on the phone only; double-tap fits; a single tap
      clicks through the zoom after the double-tap window. Taps and drags always land on the
      pixel under the finger, through the zoom. Leaving Live Screen fits the picture again.
      Phone speaker (Remote Phase 3.1): the PC's sound on a connection of its own, played ~50 ms ahead
      (at most 200 ms) with buffer sources; off by default, it starts on the tap (the gesture
      that lets audio run) and ends with Live Screen, a reconnect, another tab or a hidden
      page. The PC's speakers stay on unless the PC-speakers button mutes them (`mute 1`); the
      PC restores them when the stream ends. Refusals are toasts ("Another phone is
      listening", "Screen mirroring is off on your PC"). Inside the card, one centred state replaces a blank canvas: "Live
      Screen / Connecting to your PC…", "Reconnecting…" (three quiet tries), "Screen mirroring
      is off" (403, crimson lock, Try again), "Another phone is watching" (409, Try again), "This
      page is out of date" (404), "Live Screen stopped" (Start again), "Can't show the screen".
      Live Screen sits centred between the header and the bottom bar, with a hint line under the
      chips ("Tap to click • Hold to right-click • Pinch to zoom • Two fingers scroll" / "Pinch to zoom •
      Drag to pan • Double-tap to fit").
    - Chips (both modes, sideways scroll with a faded right edge, mono 12, 36 high): Esc, Win+D,
      Alt+Tab, Ctrl+C, Ctrl+V, Ctrl+Z, Enter, flashing lime container on tap; then the lime Keys
      pill (ink while its bar is open). Each is `cmd key/press <name>`; a refusal or silence says
      so in a toast.
    - Keys bar (a pill card): the field ("Type to send keystrokes to PC…", no autocapitalise or
      spellcheck, enter key "send"), a 36 px Backspace round and a lime Enter pill (both keep the
      phone's keyboard up). Typing is live: once per display frame the field is compared with
      what the PC already has; the PC gets backspaces back to the first changed character, then
      the new text in pieces of at most 16 bytes, so composition, swipe typing and autocorrect
      never type twice. The caret is kept at the end; a long line is trimmed from the front;
      Enter sends what is left, presses Enter and clears the field; Backspace on an empty field
      deletes on the PC.
  - Apps (Remote Phase 4A, Stitch's apps_mixer_macros light / dark). Every control names an
    entry the PC published (a key the PC made from its own entry, a mixer process id, an
    allowlisted macro id); a tapped control holds its guess until the PC agrees (1.5 s at most);
    refusals are toasts ("That changed on your PC" 404, "Already pinned, or the list is full"
    409, "Your PC couldn't do that", "Your PC didn't answer").
    - Bar: the Output pill (48 high, headphones, "Output: <device>", expand chevron) opens a
      sheet of the active outputs (current one checked lime); a pick makes it the default for
      every role. The 48 px mic round mutes every microphone (crimson container + mic-off icon
      while muted; disabled with no microphone); unmuting restores each one as it was.
    - Pinned Apps: title + lime "Edit" pill (ink "Done" while editing; hidden with nothing
      pinned); a sideways row of 84 x 84 tiles (16 corners): the app's own icon at 32 px (the
      shell's icon as a PNG, else its first letter on a container square), name (2 lines),
      a green running dot top-right; a tap opens it (lime flash, "Opening <name>"). The dashed
      "Add" tile ends the row ("List full" at 12). Edit: a tap selects a tile (2 px lime
      outline) and a bar under the row moves it left / right or removes it.
    - Add sheet (tall, 10 % from the top so the search stays above the keyboard): "Search apps
      on your PC" (filters as you type, "n of N apps"), then the PC's list (common apps, then
      its Start menu shortcuts and the rest of Start's All apps, Store apps such as Claude
      included, by name, at most 300): letter, name, a lime check when pinned.
      A tap pins it ("Pinned <name>"); the sheet stays open.
    - Open Windows (Remote Phase 4A.2; hidden with none): "N open" on the right; a sideways
      row of 176 x 64 cards: the app's icon at 28 px (or its letter), app name (12/16 600) and
      the window title (11/14, muted, one line); the window in front has a 2 px lime outline.
      A tap brings that window to the front on the PC (lime flash, "Switching to <name>").
      The row follows the PC's windows as they open, close or move to the front.
    - App Volume Mixer: "N playing" on the right ("· hold to solo" with two or more rows); a row per app with sound open on the default
      output (playing first): 36 px round with its icon (or letter), name + green dot while
      playing, percent ("Muted"), a 6 px lime track with a 16 px knob (24 px touch band), and a
      36 px mute round (crimson container + muted icon). Drags send one command in flight,
      60 ms apart, latest wins; while a finger is on a row's slider, and after release until the
      PC agrees (1.5 s at most), the PC's updates leave that slider alone, and rows are kept by
      process id so no state replaces the element under a finger. Solo (Phase 4A.2): holding a
      row's icon or name for 0.5 s makes that app play alone (the PC mutes the others and
      remembers how they were); the row gets a 2 px lime outline and a lime "SOLO" chip, and
      the header's count becomes a lime "Solo on · Undo" pill that restores them (holding the
      soloed row again does too). Empty: a card "No apps are playing sound / Apps show up here
      when they open sound on your PC."
    - Macro Deck: "Tap to trigger · Edit"; 3 x 2 tiles (84 high, 28 px icon, label): 200
      flashes lime container, 202 (Sleep Display, Lock) turns crimson with "Tap again" for 4 s,
      anything else shakes crimson. Edit shows a pencil on each tile; a tap opens the tall
      picker sheet with the 19 allowlisted macros (current one lime): Cut, Copy, Paste, Undo,
      Screenshot (Pilox's), Snip, Record (Pilox's), Show Desktop, Task View, Task Manager,
      Explorer, Play / Pause, Next Track, Previous, Mute All, Mic, Focus, Sleep Display, Lock.
      Defaults: Cut, Paste, Screenshot, Show Desktop, Mute All, Sleep Display.
  - Transfer (Remote Phase 4B; Stitch transfer_system light / dark without its repeated gauges
    and power row, which stay on the System tab):
    - Clipboard Sync card: title + paste icon; a text box (16 radius, outline border, container
      at 60 %, grows to 40 % of the screen) "Paste text or a link to send to your PC…"; wrapped
      pill buttons Send to PC (lime), Open URL on PC (open icon) and Pull PC Clipboard. A tapped
      button dims while it waits, then flashes lime container (200) or crimson (anything else)
      with a toast: "Copied to your PC’s clipboard", "Opening on your PC", "Pulled and copied
      on this phone", or the reason ("has no text" 204, "is private" 403 for password-manager
      content, "busy" 409, "Too long · 64 KB at most" 413, "didn’t answer"). Open URL takes
      http(s) only (a bare "example.com/x" gets https://); anything else is refused on the
      phone with "Only http:// and https:// links open on the PC". A Pull fills the box; where
      the page may not use the Clipboard API (plain HTTP) a lime Copy pill appears in the box's
      corner and copies by selecting the box and execCommand inside that tap.
    - Drop zone: 2 px dashed outline, card background; the whole top is one button (48 px lime
      container circle with the cloud-upload icon, "Tap to send photos or files to PC",
      "Direct Wi-Fi transfer to Downloads\Pilox"); picks several files, also takes a drag and
      drop (outline turns lime). Files go one at a time; the progress row (name, mono %, 8 px
      bar, "x of y MB · z MB/s · n more", Cancel) sits inside the zone; done turns the bar green
      with "Saved as <name>" for 2.5 s, a failure turns it crimson with the reason for 5 s.
      Files over the PC's cap are refused before sending. Reserved Windows characters in a name
      become "_" on the phone (the PC still refuses anything unsafe).
    - "Received this session" (tight card, only when not empty): the last 8 files the PC saved
      while the remote has been on, file icon, name, size.
    - "From PC" (tight card, only while files are offered; a "Save all" text button on the
      right of its head): each file a row with a download icon, its name and size; a tap
      downloads it again (`/file/<id>`, an id never reused in a run). Files come from Settings ›
      Remote's Send to phone (Phase 4B.2) or the island's shelf Share. When the PC sends files,
      an open page, on any tab, toasts "Saving N from PC" and saves each one itself (Phase 4B.3):
      one download per file into the phone's Downloads, 400 ms apart, no tap (Chrome may ask
      once to allow several). Files sent while the page was closed are only listed; Save all
      takes them.
  - Settings › Remote (PC), last line: "Launcher apps · N" (264 DIP, Edit ›) beside "Send to
    phone" (the rest): "None offered" with Choose files…, then "N offered" with Add… and Clear;
    "Choosing…" while the picker is open. Offers live in memory, survive the remote going off
    and on, and end when Pilox exits; at most 64.
  - System (Remote Phase 5B, Stitch's system_tab light / dark, protocol 9). The PC samples only
    while a phone shows this tab (1 s; never GPU temperature) and stops when none does.
    - Cards, 2 x 2: CPU (ring with the percentage, a 60-sample sparkline kept on the phone, the
      PC's thread count top right instead of a temperature), RAM (sand ring, "used / total GB",
      installed size top right), GPU (ring, short name such as "RTX 4050", dedicated memory top
      right; "Not exposed" when Windows gives no reading), Battery & Net (percentage and
      plugged state, a bolt while plugged in, download / upload rates).
    - Timer / Screen Time card: the Pilox Focus timer (25:00, Start / Pause / Resume, Reset ends
      it); Screen Time (this session since unlock) beside "+ New Reminder", a sheet with the
      text, quick times and a date-time picker ("Pick a time first" without a time).
    - Four pill toggles: Mute PC (in place of Do Not Disturb, which Windows refuses to let apps
      set), Night Light, Keep Awake (the PC and display stay awake until it is turned off, the
      remote goes off or Pilox exits), Screen Off (two taps).
    - Power card: Lock, Sleep, Restart, crimson Shutdown, "Press and hold to execute": hold 1 s
      (a fill grows) to arm, then "Confirm" for 4 s; a confirm sooner than 700 ms after the arm
      is refused ("Hold on"). Restart and Shutdown never force apps closed.
    - Screen time counts only while the display is on and the session unlocked, from Windows
      events (no polling); it resets at midnight and today's total is kept at lock and exit.

**Pilox taskbar** (round 3, 2026-12-23, off by default; Settings › Desktop): a dock of real glass,
52 DIP high, radius 18, centred 8 DIP above the bottom edge of the island's monitor. Left to right:
Start (four tiles), search, a divider, the apps pinned to the Windows taskbar and then the other
running ones in the order they were first seen (30 DIP real icons on 44 DIP places, at most 20), a
divider, the tray arrow, quick settings, time over date. A dot stands under a running app, a 14 DIP
line under the one in front. Under the pointer an icon grows to 114 % on a spring over the common
highlight; pressed it shrinks to 92 %. Places slide and the body glides (340 ms) when apps come and
go; the dock rises from the edge when switched on. A click starts the app, brings it to the front,
goes round its windows, or minimises its only one. Without the real glass: the solid body
(#0B0B0D at 92 %, stroke white 14 %).
Round 4: the name of whatever the pointer is on stands over it (26 DIP pill, #17171A at 96 %, stroke
white 16 %, 12 DIP text, 6 DIP above the body, fade 130 ms; it glides from one icon to the next). A
right click opens a dark menu centred over the icon: the app's name, New window (Open when it does
not run), Pin to / Unpin from the dock, Close window / Close all N windows; then, and alone away from
the apps, Hide the dock automatically and Dock settings. With auto-hide the dock slides out (260 ms)
550 ms after the pointer left it and back (320 ms) when the pointer touches the bottom edge.
Round 5: the tray arrow opens Windows' popup with the hidden icons, centred over the arrow, 8 px above
the dock; the dock stays, also while Start or quick settings is open.
**It makes room** (2026-12-26): other apps get the whole screen, maximised ones too. With auto-hide off the dock rests on
screen until the window in front reaches more than 9 DIP into its place (maximised, snapped, dragged there); then it
slides out as with auto-hide, the bottom edge brings it back, and it returns by itself once the place is free. The
widgets keep off its strip while it rests.

**Clipboard** (height 208). Filter chips at the top: All, Text, Links, Images, Snippets (chip 24
high, radius 12, active chip white fill with dark text); Clear and a grid/list toggle at the right.
Below, a horizontal row of cards 120×132 radius 14: a 24 DIP header band coloured by kind (image
green 30 %, text neutral) with the kind label and relative time, then the preview (image thumbnail
or 5 lines of text), then a footer with size (`615 × 303`, `9353 chars`). The newest card has an
accent outline. A round chevron button at the right edge pages the row.
As built (Phase 5): chips at y 34; a round search button and a Clear chip at the right (the
grid/list toggle is not built: one row of three cards). While the search field is open it
replaces the chips and the selected card carries the accent outline (otherwise the newest on the
first page). Cards 120 x 132 at y 64, header band 24 (images green 30 %, text and files the tile
fill) with the kind, a pin glyph when pinned and the relative time; preview: a 64 DIP thumbnail
(radius 8) or up to five 17-character lines; footer size label. The chevron (28 DIP round) sits
over the last card's right edge and appears with more than three rows. Empty: "Nothing copied
yet". Right-click pins.
As built (Phase 6 STEP 0): a 26 DIP round grid/list toggle sits left of the search button (its
glyph shows the layout a click switches to; settings.json "clip_list"). The list layout shows
the same page of three as 40 DIP rows: a 28 DIP thumbnail for images, the first preview line,
kind and size below it, the time (and pin) at the right; a paged list leaves the chevron its own
column. Chips are padded 9 DIP. Shelf tile labels that do not fit are cut in the middle so the
extension stays visible ("Repo…df.txt").

**Widgets** (height 208). Two rows. Top row: calendar tile (large day numeral, weekday and month
in the accent, week number, one week of dates with today highlighted), a round 44 DIP reminder
button, PC-stats tile (CPU, GPU, RAM each with a 70×12 sparkline and percentage, GPU temperature,
network down/up). Bottom row: full-width date tile with a wide-tracked weekday, full date and time.
As built (Phase 6): calendar tile 150 x 100 (30 DIP numeral, weekday 13 semibold and month 12
in the accent, "Week n" (ISO), the seven days of the week with today on a 9 DIP accent disc);
the reminder button in the gap; PC-stats tile filling the rest (label, 70 x 12 sparkline of the
last 32 samples in the accent, percentage; "GPU n°C" when the strip asked for temperatures and
the network rates below); date tile 54 high (weekday in the interface's font, 15 semibold
spaced 0.42 em, date 12 secondary, time 30 semibold at the right). The reminder button turns
the tab into the reminder field (the Phase 5 Reminders view) until the field closes. The
Widgets tab replaces the Reminders tab in the strip.

**Game strip** (the Game strip shape, 360 x 28): one 12 DIP tabular line "CPU n%   GPU n%
RAM n%   n°C   n FPS" centred, in place of the clock (the shared alert fade); the media thumb
and bars step aside. A card opened over it closes back into the strip.

**Controls** (height 208; as built 228, see below). Left: two vertical sliders 62×140 radius 16 (brightness, volume), value
at the top, filled portion white from the bottom, glyph at the bottom. Right: 3×2 grid of tiles
(Wi-Fi, Bluetooth, Night light, Focus, Mute, Battery) with icon circle, name, state. Bottom: a
full-width three-segment power-mode control (Battery, Balanced, Performance), the selected segment
a white pill sliding on the `MAGNET` spring.
As built: 228 DIP high (140 DIP sliders plus an 8 DIP gap and a 32 DIP power control do not fit
in 208). Tiles are 2 columns x 3 rows (124 x 41 DIP) right of the sliders, icon circle 26 DIP;
an "on" tile is accent 30 % with the glyph dark on a filled accent circle; a tile whose state is
not available is dimmed to 50 %. The selected segment's label is dark on the white pill. Mute is
the global microphone mute ("On", "Muted", "In call mm:ss"); Battery shows the PC battery and,
when a Bluetooth headset reports one, "PC n% · BT n%". Wi-Fi shows "Airplane mode" when every
radio is off. Clicking Wi-Fi / Bluetooth toggles the radio, Mute toggles the microphone, a
segment sets the power mode; Night light, Focus and Battery are read-only.
As built (Phase 9.1): an "on" tile is system blue (#0A84FF, the iOS dark-appearance blue) with a
white glyph on a white 22 % circle, the name white and the state white 78 %, in every theme (the
Deck and Stream tiles share it); inactive tiles are unchanged; the power control's selected
segment stays the white pill. Every tile acts: Wi-Fi and Bluetooth switch the radio and show
"Turning on…" / "Turning off…" at once until the radio reports (12 s at most; a refusal opens
the radio's Settings page); Night light, Focus and Battery open their Settings pages
(ms-settings:nightlight, quiethours, batterysaver or powersleep) and the first two say so in
their state line ("Off · Settings"); a power segment whose read-back differs opens Power &
sleep. Brightness drives WMI for the internal panel and DDC/CI otherwise.

**HUD alert** (the Alert shape, 300 x 44): glyph 24 DIP from the left; volume and brightness
show a 4 DIP bar (filled part on the slider spring) and the number at the right; microphone and
tool results show one line of text. 1.6 s; a mirrored toast 4 s.

**Shelf, Launcher, Deck, Settings**: same tile grammar; laid out in their own phases
following the grid and row patterns above.
As built, Shelf (Phase 5, height 208) is a 5 x 2 grid of 72 DIP tiles (40 DIP shell thumbnail,
file name 12 DIP), a chevron for more than ten items, "Drop files here" when empty, the whole
view tinted while a drag is over the island; right-click removes. Reminders (Phase 5, a tab of
its own until the Phase 6 Widgets tab, height 208): a 36 DIP phrase field with the placeholder
"Remind me… in 20m stretch · at 5pm · tomorrow 9:00", a hint line (next due time or the parse
hint), then the next three as 30 DIP rows (text, due label, Done check). The reminder alert in
the Alert shape: bell glyph, text (84 DIP), then 5m, 15m, 1h and Done pills (36 x 24).
As built, Settings is a 3-column x 4-row grid of 52 DIP tiles (title, value): Theme, Mode and
Screen capture step on click; Lyrics (off by default, "On (lrclib.net)" when on) is the network
egress switch of module 1; Notifications shows the listener state; the six hotkey tiles show
the binding or "(in use)".
As built (Phase 8), Settings has two pages and a 26 DIP foot under the grid (card height 300):
the foot reads "More settings ›" (page 1) or "‹ Back" (page 2) and switches pages; a result
("Exported to …", "Imported", a refused entry) replaces it until the next switch. Page 2: Autostart,
Pilox taskbar (since round 3 on the Settings window's Desktop page), Deck address, Export settings, Import settings, First-run tips,
Weather place, Claude hooks (copy), Codex notify (copy), Launcher, Data folder, Version.
Where a value used to name a settings key, the foot (Weather place, Deck address) or the Stream
tab's hint line (the chat address) becomes a field in the Web tab's URL-field grammar ("Type …
· Enter saves · Esc cancels").

**Bento cards** (Step 10a, desktop widgets). Since the Dot-Matrix Bento
redesign (Phase 1, 2026-12-04) the material is the **Matte Bento design system**
(`src/render/matte.rs`, after a design made with Google Stitch, "Stitch" below). Strictly flat: no backdrop, blur, specular edge or shadow; Clear alone
is glass (the owner, 2026-12-23).
* Clear's glass (`platform/panes.rs`; cards only: the text clocks stay bare lettering on the wallpaper,
  the owner, 2026-12-24): the wallpaper bends inwards over a bezel of 40 % of the short
  side (at most 42 DIP), strength 1.9 x the bezel, frost 1.5 DIP on the flat part, smoke from 5 %
  over a dark wallpaper to 50 % over a white one, bright rim. It swells up in 0.9 s when it appears.
  Micro-labels are white at 77 %, unlit dots white at 23 %.
* Surfaces (Settings › Style): Dark = Matte Obsidian #0E0E10 with a 1 DIP inner border #222226;
  White = #FFFFFF; Blush = #F9CBE1; Clear = Liquid Glass (round 4, below), no plate at all where
  the real glass is off. White and Blush take dark ink
  (#0E0E10, muted #5A5A60); a line left white ("no colour of its own") follows the surface's
  ink. Plate opacity scales the surface. Older settings files say "frosted": it loads as Dark.
* Accents: Matcha Lime #C4E59F (live state, primary actions: lime label on #181C14 with a
  #38442C border); Pastel Rose #F6A9C9 (charts, alerts, badges: on #1C1518 / #44323A); Muted
  Warm Gray #8A8A90 for micro-labels; unlit LED dots #2A2A2E.
* Geometry: one card radius 26 DIP (cards, sheets, the photo); pills are full (height / 2) with
  a 1 DIP border; icon badges are 30 DIP circles. Slots: 1x1 is 158 DIP square, 2x1 is 328 x 158
  (two squares and the 12 DIP gap), Wide Slim 2x0.5 is 328 x 73 (two stacked with the gap are
  one square tall; it also snaps to the half-row line), 2x1.5 is 328 x 243 (a row and a half:
  a Wide Slim card fits flush under it; it snaps to half rows too); the home stack pairs
  squares (Clock + Timer, Now Playing + Reminders, Battery + World) and gives 2x1 and 2x0.5
  cards a row and the 2x1.5 a row and a half (Weather, Stats, the Calendar with the Audio
  Visualizer flush under it), the seventh square (the Photo) alone last. A card that would
  pass the work area's bottom margin starts the next column; the Calendar and the
  Visualizer under it move together.
* Type: big numbers, clocks and metrics in the LED face "Pilox Dot": round dots on a 5 x 7 grid,
  pitch 0.1 em, dot 78 % of the pitch, digits tabular at 0.6 em (`modules/widgets/dotmatrix.rs`;
  0-9, A-Z, `: . , - + / % °` and space; anything else falls back to the next family). Titles
  and labels in the interface's sans (§3): display 48 / 40 / 28 (LED), headline 18/600, title
  15/600, body 13, labels 12/500 +0.4, 11/600 +0.8 uppercase, 10/500 +0.6. A number below 28 DIP
  is `matte::NUMBER`, the sans at 17/500 with tabular digits (2026-12-26): small dots were too
  thin to read.
* Primitives: `BentoCard` (shell), `PillButton` (uppercase 11/600 label; Lime primary, Neutral
  #222226 secondary), `icon_badge` (30 DIP tinted circle around a 7 x 7 pixel icon),
  `pixel_icon` (PixelDotIcon), `LedDotBar` (dim row under a lit row clipped to whole dots; a
  running bar is one stepped DWM key-frame animation), `DetailSheet` (the click-to-expand host).
  Everything is event-driven: a static card costs 0 ms of CPU.
The faces below are the interim Step 10a ones on the new shell (lime replaces orange and blue,
rose replaces red) unless the entry says Dot-Matrix Bento Phase 2; Phase 2 has rebuilt all
eleven widgets with the primitives above.
* Clock 1x1: analog dial (soft disc, 48 minute ticks 36 % white, 12 bold hour ticks, numerals 1-12
  14 semibold), white hour (5 DIP) and minute (3.6 DIP) hands set on the minute, optional orange
  1.4 DIP second hand turning once a minute by itself; or a digital style (the text-clock
  presets Minimal, Horizon, Stack, Seconds, Mond) centred and fitted inside the margin.
* Focus timer 1x1 (Dot-Matrix Bento Phase 2; Obsidian by default): uppercase label-sm lime
  header, one 30 DIP pill full width on the bottom padding. Idle: "FOCUS TIMER" centred, a
  scroll-wheel picker centred on the band (the island stepper's lengths one step down and up,
  number (17) muted, e.g. "20" / "30"; the picked length LED 40 in the card's ink, "25:00"; 6 DIP
  gaps), START SESSION (lime). A click on a neighbour or a wheel notch over the card steps it
  (away: shorter; not in edit mode, where the wheel sizes cards); the three click bands are
  28 DIP each. A click on the picked length opens a field: a 96 x 44 lime pill with the
  digits typed in LED 40 lime (the current length muted until a digit is typed; at most 3),
  "MINUTES, THEN ENTER" (label-xs, muted) under it. Enter or a click away sets the length
  (clamped to 1-180; nothing or 0 changes nothing), Esc cancels, START SESSION sets it and
  starts. Running: "FOCUS TIMER" (a
  break: "BREAK") left with a 6 DIP lime dot right, the countdown LED 40 (28 past the hour),
  a 12-dot lime LED bar 12 DIP under it filling with the elapsed share (DWM steps it), PAUSE
  (rose). Paused: the dot muted, the bar held, RESUME (lime) beside a 30 DIP reset badge (a
  pixel cross; ends the session). Session done (a focus session ran to its end): "SESSION
  DONE" centred, "00:00" LED 32 lime ringed by nine lime dots (big on top and at the lower
  sides), START BREAK (lime) starts a 5-minute break; the widget menu's End declines it. A
  break's end goes back to Idle ("Break over" on the island).
* Now Playing 1x1 (Dot-Matrix Bento Phase 2, Stitch "widget-now-playing" and its paused and
  idle states; default Style Obsidian, White / Blush / Clear when picked). The transport:
  previous and next 24 DIP discs either side of the 34 DIP play disc (10 DIP gaps, centred),
  dark on every Style (#222226; the play disc #181C14 while playing, #0E0E10 otherwise),
  pixel icons (prev / next 6 x 7 at 1.5 DIP, play 5 x 7 / pause at 2 DIP). Playing: the
  play disc carries a 2 DIP ring, #38442C track under a matcha-lime arc from 12 o'clock
  showing where the track stands (DWM runs it from the true position at the playback rate;
  it holds while a fullscreen app covers the widgets), the pause icon lime, prev / next
  white. Paused (or Stopped): a still #8A8A90 ring, a white play icon, muted prev / next.
  - Playing: a 44 DIP rounded-square art tile on the padding (10 DIP corners, 1 DIP #222226
    border on Obsidian; without artwork the unlit-dot tile with the pixel note, muted), 10
    DIP after it "title" (title-sm, ink, cut before the heart) over the artist (label-xs,
    muted), the stack centred on the art; Stitch's heart (7 x 6 pixel, rose; ink on White /
    Blush) on the right padding level with the title; decorative (Windows media controls have
    no like). The transport on y 87. A 1 DIP hairline at y 111, then the band on y 127: a
    7 x 7 pixel note and the line 6 DIP after it (body-sm, cut with an ellipsis): the synced
    lyric line showing (note lime, line in ink; empty between lines), else the album (note
    and line muted), else nothing (no note).
  - Paused: "MEDIA" (label-xs, muted) left and the dark PAUSED (or STOPPED) status pill right
    on the header line, the art tile dimmed to 50 % with the title and artist (both muted)
    centred between the header and the transport, the transport on the bottom padding.
  - Idle (no media session): "MEDIA" top left, Stitch's 8-dot note (muted) over "Nothing
    playing" (body-sm, muted) centred above a full-width neutral OPEN PLAYER pill on the
    bottom padding.
  Clicks: prev / play-pause / next (28 / 36 DIP targets) send the media command; OPEN PLAYER
  starts the app that last played media (its AppUserModelID, remembered in settings.json
  `media_app`; an executable name through the App Paths, else `shell:AppsFolder\<id>`), else
  Windows Media Player; anywhere else opens the 2x2 sheet. Wakes: media events and the lyric
  timer (a new synced line, only while the card is pinned, playing and seen) redraw this card
  alone; the ring is a DWM animation; paused or idle nothing runs.
* Reminders 1x1 (Dot-Matrix Bento Phase 2, Stitch "widget-reminders"; default Style Obsidian,
  White / Blush / Clear when picked). Header: the rose `icon_badge` (pixel check) on the
  padding, "Reminders" (title-sm 15/600, ink) over "3/7 done" (label-xs, muted), the stack
  centred on the badge, gutter-sm after it. Three rows (middles at 62 / 81 / 100 DIP): a 12 DIP
  indicator on the left padding and the title (body-sm 13, cut with an ellipsis) gutter-sm
  after it. Indicator: pending = a 1 DIP ink ring, bright title; overdue (pending past the
  time it was first due) = solid pastel rose; completed today = the lime disc with a dark core
  (Stitch's 6-in-14 ratio), muted title struck through at its x-height (1 DIP). On White and
  Blush the lime and rose indicators are ringed in ink. The rows shown: the day's list (below)
  from one row before the first pending row, so the last ticked one stays in view. Bottom:
  M T W T F S S (label-xs, muted; today's letter in ink) over two rows of 6 DIP dots, last
  week then this week, seven columns across the padding (pitch 18), 9 DIP between the rows,
  the lower row on the bottom padding: a day with at least one completion is lit (lime; ink on
  White and Blush), others the surface's unlit dot; days after today stay unlit. Empty card
  (nothing pending): "REMINDERS" (label-sm, muted) top left, Stitch's seven-dot lime check (r 2 on a
  4 DIP step) over "All clear for today" (body-sm, muted), centred between the title and a
  full-width lime "+ ADD TASK" pill on the bottom padding. "X/Y": X = completed today, Y = X
  plus every pending reminder and untimed item. The day's list: pending and today's completed
  reminders by the time they were first due (overdue first), then open untimed items, then
  today's completed ones; at most 64. Clicks: an indicator ticks the row, or opens a ticked one
  again; anywhere else (the pill too) opens the 2x2 sheet with the quick-add field taking the
  keys. Data: the reminder and to-do stores (T2 sends both after every change, plus today's
  completed rows and the days with a completion in the last two weeks; completed rows are
  kept 14 days). Wakes: a store answer, a reminder coming due (the alert's timer, which is also
  when a row turns overdue), and the widget one-shot at local midnight; nothing animates.
* Battery 1x1 (Dot-Matrix Bento Phase 2; Style White by default, Obsidian / Blush / Clear when
  picked): "POWER" (label-sm, muted) top left, the status pill top right on the same line
  (label-xs on a dark pill, #222226 on Obsidian: a lime dot + CHARGING; ON BATTERY, FULL, AC
  POWER plain), the level in LED display-xl ("84%", "AC" without a battery) centred between
  the header and the meta row, the meta row (time left as number, 17: "2H 15M", "18M", "12H";
  "AC" on the charger, "--" while Windows estimates; its label right: REMAINING / PLUGGED IN /
  ESTIMATING / NO BATTERY) 8 DIP above a 10-dot charge bar on the bottom padding (a dot per 10 %,
  ink on unlit; charging: the full dots and a lime dot taking charge). Low power (on battery,
  20 % or less): the card turns Obsidian whatever its Style, "POWER" label-xs, the rose pill
  with a rose dot + LOW POWER, the level and lit dots rose. ("POWER STATUS" from the Stitch
  sheet does not fit beside a pill in 126 DIP.) Updates only on Windows power events.
* World Time 1x1 (Dot-Matrix Bento Phase 2; Obsidian by default): "WORLD TIME" (label-sm,
  muted) top left; up to three rows 40 DIP apart, filled from the top, the third one's time's
  ink on the bottom padding, 1 DIP hairlines between drawn rows. A row: a 14 DIP dot icon (sun
  lime by day, crescent moon rose from 18:00 to 05:59 there; both in ink on White / Blush),
  the place 8 DIP after it in title-sm 15/600 upper-case (cut with an ellipsis to the room
  left of the time), the time as number (17) right-aligned on the padding ("02:50";
  24-hour by default, Settings › Time format makes it 12-hour without AM / PM). Rows come from
  the widget's zones in settings.json (at most three; NYC / LON / TYO on a new card): a
  listed city's code with its standard offset and summer rule (USA / Canada, EU / UK, south-east
  Australia, New Zealand: an hour ahead in their summer), UTC, or "This PC's time" (label
  HOME, follows Windows). Right-click: "Remove <row>" per row and "Add time zone" (This PC's
  time, UTC, then Americas / Europe & Africa / Asia / Oceania submenus, 59 cities, "Name
  <tab> UTC+5:30"); greyed at three rows. With one or two rows a full-width neutral
  "+ ADD ZONE" pill sits in the first free row (kept inside the bottom padding) and opens the
  same list. Empty (no zones): a muted 21 DIP dot globe and "No time zones" (body-sm, muted)
  centred between the header and a full-width lime "+ ADD ZONE" pill on the bottom padding.
  Updates on the minute boundary only.
* Photo 1x1 (Dot-Matrix Bento Phase 2): the picture fills the card edge to edge, centre-cropped
  (never stretched) inside the 26 DIP clip, with a 1 DIP #222226 inner border over it. Centred
  on it the date badge: a 90 DIP flat disc of white at 88 % with a faint 1 DIP dark hairline,
  the photo's date as number at 20, #0E0E10 ("DEC 04": EXIF date taken, else the file's date)
  and "MEMORIES" label-xs #5A5A60 4 DIP under it, centred as one block. Right-click: "Choose
  photo…" and "Date badge" (on by default; off leaves the picture alone). While the picture is
  read the card is the bare shell. No picture (none picked and none in Pictures), or the picked
  file gone or unreadable: a muted 21 DIP dot frame icon and "No photo" / "Photo unavailable"
  (body-sm, muted) centred above a full-width lime CHOOSE PHOTO pill on the bottom padding,
  which opens the Open dialog (images). Slideshow: a click on the picture (or right-click
  "Next photo") shows the next picture by name in its folder, wrapping round (jpg, jpeg,
  png, bmp, gif, tif, tiff, webp, heic, jxr; one level, 512 files looked at); the picture
  shown stays until the next is decoded, and the new one is saved as the frame's picture.
  "Choose folder…" starts at a folder's first picture by name; with nothing picked the
  newest in Pictures, then the slideshow through Pictures. "Change every" Off / 5 min /
  30 min / 1 hour (settings.json `photo_every_min`) is a one-shot timer re-armed each time,
  only while the card is pinned, skipped while a fullscreen app covers the widgets' monitor.
  Right-click: Next photo, Choose photo…, Choose folder…, Change every ▸, Date badge.
  Settings › Widgets › Photo frame: Photo (Choose…), Folder (Choose…), Change every
  (segments), Date badge (switch), between Size and Style (ten rows: the card scrolls).
  Changes only when a picture is read, picked or stepped to.
* Weather 2x1 (Dot-Matrix Bento Phase 2): the hero row on the top padding: a two-tone pixel
  glyph for the sky (10 x 7 dots at the temperature's own LED pitch, 4.8 DIP: sun, rain, snow
  and lightning in white, cloud and fog in matcha lime; dark ink on White / Blush), a gutter-md
  after it the temperature in LED display-xl ("30°", in the card's ink colour), then "H 35°"
  over "L 16°" (label-xs, muted, caps 4 DIP apart); right-aligned the place (title-sm, its
  name, else "28.61°N 77.21°E") over the condition (label-md, muted, "Partly cloudy"), each cut
  to the room left. On the bottom padding six forecast columns across the content width
  (WED to MON): weekday (label-xs, muted), a 7-dot-wide glyph at 3.5 DIP pitch, the high
  (label-xs, ink) and the low (label-xs, muted), 5 DIP apart. Degrees C, or F (right-click
  "Fahrenheit (°F)"; converted on the PC, no new request). Placeholder (no forecast held):
  "WEATHER" (label-sm, muted) top left with a dim status dot top right, Stitch's ten-dot dome
  outline beside a muted LED "--°" centred above a half-width pill on the bottom padding:
  Loading (a request on its way) has no pill; Offline (the last request failed) has the muted
  OFFLINE • RETRY (asks at once); Off (weather off or no place) has the neutral SET A PLACE,
  which opens Settings at the place field ("New Delhi, 28.61, 77.21": the name is optional).
  A failed request keeps the last forecast up. Changes only on an answer, a click or the
  menu; Open-Meteo is asked every 30 min while the card is pinned and weather is on.
* System Stats 2x1 (Dot-Matrix Bento Phase 2): four views, CPU (Stitch's card), GPU, RAM and
  Network. A click anywhere on the card steps to the next (CPU, GPU, RAM, Network, CPU);
  right-click "View" and Settings › Widgets › View (segments CPU / GPU / RAM / Network) pick
  one; the card keeps the last (settings.json `stats_view`). Header on the top padding: the
  30 DIP rose icon badge (pixel memory chip), gutter-md after it "System stats"
  (headline-md, ink) over the view's summary (label-md, muted, cut to the room), caps 7 DIP
  apart and centred on the badge; right-aligned on the header line four page dots (5 DIP,
  9 DIP apart: the view's lime, ringed in ink on a light card; the others unlit). Below, on
  the bottom padding: two readouts side by side (68 DIP columns, gutter-md apart; label-xs
  muted 4 DIP over an LED display-md value in ink, "--" before a sample), and a chart from
  gutter-md after them to the scale column: six bars (5 DIP apart, 4 DIP rounded tops, a
  measured bar at least 2 DIP) in Stitch's rose fade (#F6A9C9 to 35 % at 68 % to 8 % at the
  base); each bar is the mean of 5 samples (10 s at the card's 2 s pace, so the six span a
  minute), the newest still filling. A 1 DIP matcha-lime line at the running average
  (about the last 100 s) with a 3 DIP lime dot at its end; scale labels right-aligned on
  the padding: top, the average (lime, on the line, kept clear of the others), base.
  - CPU: "CPU 34% • RAM 11.4 GB" (RAM used = load x installed memory); CPU LOAD, RAM USAGE;
    CPU bars; 100% / 56% / 0%.
  - GPU: "GPU 41% • CPU 34%"; GPU LOAD, PEAK 1 MIN (the minute's highest bar); GPU bars.
  - RAM: "RAM 11.4 of 16.8 GB"; RAM USAGE, USED GB ("11.4"); RAM bars.
  - Network: "↓ 1.2 MB/s • ↑ 84 KB/s"; DOWN MB/S and UP KB/S (the unit in the label, the
    number in LED); download bars against a 1-2-5 top (at least 10 KB/s), labels "5M",
    the average ("1.4M"), "0".
  High Load (CPU or GPU view, the load from 85 %, back below 80 %): the badge, "CPU peak" /
  "GPU peak" (title-sm, gutter-sm after the badge), the load in rose as number (17)
  right-aligned on the header line; no subtitle, dots or readouts; the bars run the full
  width (6 DIP apart) in Stitch's critical fade (65 % at 55 %, 16 % at the base), the top
  label rose. White / Blush: the bars in the same fades of dark ink, the line and its value
  in ink, the dot lime ringed in ink. Every view's minute is measured while the card can be
  seen, so a click shows a full chart at once. Changes only on a sample whose texts, whole
  percents, bars or average differ; the sampler runs only while the card can be seen (not
  under a fullscreen app on the widgets' monitor unless they are on top; Win+D keeps it)
  and the bars start again after a pause.
* Audio Visualizer Wide Slim 2x0.5 (Dot-Matrix Bento Phase 2; replaced the top-edge wave, a
  saved wave becomes the card in its home once): on the left padding an 8 DIP status dot, a
  gutter-sm after it the state in label-sm (muted): LIVE AUDIO (lime dot, ringed in ink on a
  light card), SILENT, MUTED or IDLE (unlit dot). On the right padding the 36 DIP speaker
  button: rose disc with the pixel speaker sounding (8 x 7 at 2 DIP); muted, the grey disc
  ringed in unlit dot grey with the speaker crossed out. Between them, centred (placed for
  the widest label, so it never moves), the LED waveform: 19 columns x 7 rows of 4.5 DIP dots
  at a 7.5 DIP pitch, mirrored about the centre column (lows in the middle, highs at both
  edges: the 36 bands folded into 10 columns, each its loudest band) and the middle row. Live:
  the full unlit grid, the middle row lit, and a column's level lighting dots outward (a
  level between whole dots grows the next dot); core dots (the middle three rows) matcha lime,
  the outer peaks pastel rose; on White / Blush a dark ink core and lime peaks ringed in ink.
  DWM eases each ~30 Hz update over 40 ms. Silent (playing but under the noise floor for about
  1.5 s, decided by the capture thread), Muted (the speakers muted, by the button or anywhere
  else) and Idle (nothing playing, or the loopback unavailable): the lit dots and the outer
  rows fade out in 200 ms, leaving Stitch's flat baseline (the middle row's unlit dots), and
  every animation stops. The button toggles Windows' default speaker mute (shown at once,
  confirmed by the volume callback). The capture runs only while the card is pinned and seen
  (not under a fullscreen app on the widgets' monitor unless they are on top; Win+D keeps
  it), media is Playing and the speakers are not muted; a level update writes to this card
  alone.
* Calendar 2x1.5 (Dot-Matrix Bento Phase 2; new kind, Stitch "widget-calendar"; default Style
  Soft Blush Pink). Header on the top padding: "Calendar — Dec" (headline-md 18/600, ink, left)
  and the weekday and date "SUN 06" (label-md, uppercase, ink, right, on the title's ink centre
  line). The dot matrix: 15 week columns x 7 rows, Monday at the top, from the week holding
  the 1st of this month (this month always fills the first 5-6 columns, the ~10 weeks after
  it follow), filling the width left of the MON-SUN labels (label-xs, ink, right-aligned on
  the padding, 8 DIP gap), centred between header and footer; pitch = that width / 15
  (~17.7 DIP), dots 78 % of it. A dot is: before the 1st, not drawn; a day of this month
  already gone, solid ink (the colour wheel's colour when one is picked); today, matcha
  lime; a day still ahead this month, the open dot; a day after this month, the dim dot; a
  day still ahead with a pending reminder, pastel rose. On White and Blush, today and the
  reminder days are ringed in ink (1.5 DIP). Open / dim dots: Blush white / ink 10 %; White
  blush / ink 10 %; Obsidian and Clear #5A5A60 / #2A2A2E. Footer (label-xs, ink, uppercase)
  spread edge to edge on the bottom padding: "WEEK 49" (ISO week), "DAY 6 OF 31", the
  reminders in the grid ("5 EVENTS", "1 EVENT"; left out when the next is beyond it) and the
  next one ("NEXT TODAY", "NEXT WED 09" this month, "NEXT JAN 14" after it); with none
  ahead, "NO EVENTS" instead of the last two. When the labels cannot keep 12 DIP apart, the
  first ones go. The data is the reminder store (every pending reminder's local day, sent by
  T2 with each reminder change; at most the store's 200). No detail sheet (Stitch draws
  none); a click does nothing of its own (right-click: the generic card menu). The only
  wake is the widget one-shot at local midnight; a reminder added, done or snoozed redraws
  it; nothing animates.

**Bento sheets** (Now Playing, Reminders): grown out of the card (scale 0.92 to 1, fade in,
300 ms ease-out; close 180 ms fade and shrink to 0.96), placed at the card's top-left and kept
on screen (the `DetailSheet` host: Matte Obsidian #0E0E10, 1 DIP #222226 border, radius 26).
Esc, Back / close or a click outside closes it.
* Now Playing 2x2 (328 x 328, Stitch "Now Playing expanded detail"), 20 DIP padding. Header:
  a 72 DIP art tile (12 DIP corners, #222226 border), 14 DIP after it the title (headline-md,
  white) over the artist (body-sm, muted), and the transport under them (prev / next 28 DIP,
  play 34 DIP with the card's ring, its bottom on the art's); a 32 DIP #222226 close circle
  with a muted pixel cross top right (= Back). Scrubber row on y 120: the elapsed time in
  number at 13, matcha lime ("01:48") on the left padding, the length muted ("03:42", "1:02:05" past
  an hour) on the right, each in 42 DIP (a longer one scaled down to it), and between them
  16 pill segments (6 DIP tall, 3 DIP apart), lime up to where the track stands over unlit
  #2A2A2E, run segment by segment by DWM while playing; a click or drag seeks (on release).
  Volume row on y 150: the pixel speaker (crossed out while muted or without an output),
  ten rose dots at a 12 DIP pitch (10 % each; a click or drag sets the system volume up to
  the dot), and the default output's name (label-md, muted, cut) right-aligned on the
  padding: a click switches to the next active output. A 1 DIP #222226 hairline at y 172,
  then three 38 DIP lyric slots: the line before (body-sm, muted), the current one (title-sm,
  white), the next (body-sm, muted), a long line scaled down to 80 % then cut. Without synced
  lines: "Finding lyrics…" while the lookup is out, else the album (title-sm) over "No synced
  lyrics" (or that alone). Nothing playing: "Nothing playing", muted transport, no scrubber.
  The times move once a second only while the sheet is open, the track plays and the widgets
  are seen.
* Reminders 2x2 (328 x 328, Stitch "Reminders expanded detail"), 20 DIP padding. Header: the
  rose badge, "Reminders" (headline-md 18/600) over "3 of 7 completed" (label-md, muted) 12
  DIP after it; a 32 DIP #222226 close circle with a muted x top right (= Back). The list from
  y 64: five 38 DIP rows with 1 DIP #222226 hairlines between drawn rows; a 14 DIP indicator
  (the card's states), the title (body-sm, cut to fit) 12 DIP after it, and on the right
  (label-xs) the time it is first due, muted ("09:30" today, "Tomorrow 09:00" / "08/12 09:00"
  later; untimed items none), led by a rose "OVERDUE" tag gutter-sm before it on an overdue
  row. Longer lists scroll a row per wheel notch over the sheet (the last page stays full); a
  2 DIP thumb in the right padding shows the position. Opens at the card's first row. Five
  row visuals exist; scrolling re-binds them. Quick-add on the bottom padding: a 40 DIP pill
  (#222226, 1 DIP #2A2A2E border), "Add a reminder..." (body-sm, muted) after the caret 16 DIP
  in, and a 28 DIP lime "+" (on #181C14, #38442C border) 6 DIP from the right. Enter or "+"
  adds: a time in the words ("call Sam at 5pm", "tomorrow 9:00 standup") makes a reminder,
  anything else an untimed item. Clicking an indicator ticks or reopens that row.

## 5. Motion


* Shape: `EXPAND` / `COLLAPSE` springs. Content fades with the `CONTENT` spring and is never
  visible while the shape is below 60 % of its target area; as it fades in it scales from 0.96
  to 1 about the card's top centre. On collapse the stiffer `CONTENT` spring and the area gate
  take it out before the shape has shrunk.
* Switching tabs: outgoing view fades to 0 and shifts 8 DIP against the direction of travel;
  incoming view fades in from 8 DIP on the other side; card height springs to the new view's height.
* Tile press: scale 0.97 on pointer down, back on release (`MAGNET` spring).
* Sliders follow the pointer directly; the fill catches up with a `MAGNET` spring when set by a key
  or by the system.
* Respect the system "animation effects" setting: when it is off, springs become critically
  damped with stiffness × 4 (near-instant, no overshoot).

## 6. Accessibility and input

* Minimum pointer target 28×28 DIP. Text contrast ≥ 4.5:1 on solid themes; on glass themes text
  sits on a 30 % dark scrim tile when the backdrop is light.
* Every interactive element has a name exposed through a UI Automation provider on the proxy
  window (added with the module framework in Phase 3).
* High-contrast mode switches to the Matte Black theme with system colours for text and accent.

## Round 6 (2026-12-24)

* **Notifications tab:** only where Windows lets Pilox read notifications (package identity); without it the
  icon is not in the tab row.
* **Settings › Calls › Hotkeys:** a switch "Global hotkeys" (on) above the rows; each row names the real
  combination. Ctrl+Alt with a letter that an installed keyboard layout types with AltGr becomes
  Ctrl+Shift+Alt, or Ctrl+Alt+Win when the capital is typed with Shift+AltGr too. The Indian English
  layout keeps Ctrl+Alt.
* **Settings › Streaming:** a masked field for the OBS password.
* **Permission card:** a command is shown whole, because Allow runs all of it: beside the tool's name when it fits
  there, else in up to six rows of 17 DIP under it (`ask_view::wrap_rows`). A longer one (six rows, 300 characters)
  gets no card: the island says that the agent needs an approval, and the agent's own prompt asks. A file outside
  the project shows from its root. Any other request shows all of its fields, one to a row ("url: …"), and a
  connector's tool its own name and "via <connector>"; what does not fit is left to the agent's own prompt too, so
  the card never stands there without saying what it is about. A command that Claude Code wants to run without its
  sandbox (`dangerouslyDisableSandbox`) has "Runs outside the safety sandbox" as its first row.
* **Phones** (Settings › Remote, "Phones · N ›" beside the PIN): a list like Pinned apps, one row per paired phone with
  its name, "Used today" or "Last used 24/12", and Remove. New code changes the PIN and leaves the phones alone.
* **Pairing card:** "iPhone", "iPad", "Android" or "A device", then "wants to pair", Deny and Allow, on the same card.
  It stays until it is answered or the phone gives up (45 s).
* **Dates and units** follow Windows' region on the first start (12/24 h, °C/°F, day and month order).
* **Logo** (the owner's choice, 2026-12-26; the lime capsule before it read as a switch): the glass cat, Mochi's face
  in the shape of the island, a pill with ears, in clear glass before the setting sun. `assets/logo/pilox.svg` from
  64 px up; under that `pilox-small.svg`, the same cat larger and in plain cream, without the ears' pink and the
  cheeks under 24 px and without the mouth under 40. `scripts/app_icon.py` makes from both: `assets/pilox.ico` (exe,
  tray, Settings' taskbar button, setup program), the phone page's icons, the Store's pictures and the listing's icon.
* A second start of Pilox opens the island; a failed start says so in a box.

## Round 7 (2026-12-26)

* **Settings pages:** the title at y 58, the page from y 120; no label over the title. Every row whose value is one
  of a few shows them all (`Control::Segmented`, 88 DIP a segment): Mode (Notch, Floating), Visibility, Game mode
  (Strip, Hide, Off). Only Monitor still steps, since its list has no fixed length.
* **Settings › Island:** two groups, "Placement" (Mode, Visibility, Monitor) and "Look" (Real Liquid Glass, Mochi
  companion, Hide from screen capture). Visibility reads Auto-hide, On desktop (shown on the desktop, tucked over
  apps; its id is still `overapps`), Always.
* **Settings › Widgets:** six cards a row, so the eleven kinds take two rows and further clocks a third; 20 DIP between
  the grid and the parts under it.
* **Settings › Panels:** no Launcher row (Settings › Remote has it). With it and the Notifications row of the Store
  version the page was longer than the window.
* **One name for one thing:** "Remote" for the phone's page everywhere (it was also Deck and Phone remote); a widget
  has the same name in Settings, in menus and on its card. Sentence case, but for names (Liquid Glass, Claude Code).
* **Widget headers:** a small card without a badge has a label (LOCAL TIME, POWER, REMINDERS, WEATHER: label-sm); a
  card with a badge, and a wide one, has a title.
* **The pill:** a glyph beside the clock (moon, REC dot, agent ring) fades in over the last 6 DIP of its room, so it
  never lies over the time.

* **Notifications tab** (the Store version): "Checking notification access…" from the first moment until Windows has
  answered; then the newest rows, "No notifications yet", or what is wrong with one button to Windows' page.
* **Weather and load in words:** sentence case ("Partly cloudy", "CPU peak").

### The phone's page (Round 7, step 3)

* **Type** (the phone's own font): text 16/22, sheet title 22/28, card title 17/22, label 15/20, number 14/18, small
  13/18, bottom bar 12/16. Every field is 16 px: under that an iPhone zooms the page when the field is tapped.
* **Touch:** everything pressed is at least 44 px high but the live screen's own bar (40, or 36 wide under 360 px) and
  the sliders of App volume (40). Chips and small pills look 36 px high: a 4 px transparent border (`background-clip:
  padding-box`) takes the finger around them.
* **Sliders** (`slideTouch`): a finger that lands on one says nothing until it has moved 8 px sideways or has left
  again (a tap). A finger that scrolls the page over a slider changes nothing.
* **Lock** has a lock, on a plain round button; crimson after the first tap, as before.
* **Live line:** only "Waiting for the PC…" (after 0.8 s) and "Offline"; nothing while all is well.
* **Island card:** the theme chips, then Focus mode, Game mode and Hide island as three equal tiles, icon over name.
  The focus card's state stands beside its name. An empty Next reminder says "Nothing coming up".
* **Names:** Volume, Pinned apps (also in Settings › Remote, it was Launcher apps), Open windows, App volume, Shortcuts
  (it was Macro Deck) with Edit / Done, Clipboard, Open link on PC, Get PC clipboard, Screen off, Shut down, "Press and
  hold". Sentence case, but for Windows' own names (Task Manager).
* **From 700 px** (a tablet, a phone on its side): two columns; under 500 px of height the trackpad has its two
  buttons at its right. **Under 360 px** the theme button (it is in the System tab's sheet too) and the focus card's
  state step back.
* **The pairing page** (`pair.html`, served at `/`): the page's colours in both themes, the island's capsule, "Pair with
  your PC", the PIN field, a lime Pair. Messages: "The PIN has six digits.", "That is not the PIN. Look again on
  your PC.", "Too many tries. Wait a minute, then use the new PIN.", "Can’t reach your PC. Check that both are on the
  same Wi-Fi.", "Now press Allow on your PC, at the top of its screen.", "This phone was not allowed. Look at the top of
  your PC’s screen and try again.", "Pairing is closed. On your PC, open Settings › Remote again, then try once more.", "Your PC’s
  list of phones is full. Remove one there, in Settings › Remote." An iPhone keeps a home screen app's data apart from
  Safari's, so the app asks for the PIN once more; the home screen tip says so.
* **Live screen:** the pill at the top right shows the frame rate only while pictures arrive (never under 360 px). A
  message with a button is 240 px high, taller than the picture of a small phone. The hint breaks between its phrases.
  On a phone on its side the picture is at the left; the keys, the field and the hint are beside it, clear of the
  bottom bar, and a message leaves its icon out.
* **Home screen tip:** an iPhone or iPad is told Share, then Add to Home Screen; others the browser's menu.

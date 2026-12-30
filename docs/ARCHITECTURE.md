# Pilox — Architecture

Native Windows 11 island overlay. This file is the single source of truth for design.
`RULES.md` holds the rules for the code, `UI_SPEC.md` the look. "Phase", "Step" and "Round" are the order
in which Pilox was built.

Sections: 1 Stack · 2 Directory tree · 3 Threads · 4 Memory · 5 Windowing and input ·
6 API signatures · 7 Spring engine · 8 Visual effects · 9 Modules · 10 Platform limits

---

## 1. Stack decision (locked)

**Rust (stable) + `windows` crate (windows-rs) + Windows.UI.Composition visual layer.
Direct2D/DirectWrite only for text and icon surfaces. No Electron, no WebView2 at idle, no async runtime.**

| Criterion | Rust + windows-rs | C# .NET 10 NativeAOT | Verdict |
|---|---|---|---|
| Idle working set | 8–15 MB typical; no runtime, no GC heap | 18–30 MB; GC heap plus CsWinRT projection sits on the 30 MB ceiling before any feature exists | Rust |
| Liquid Glass | Composition effect graphs run inside DWM; we only describe them | Same API, but effect interop under AOT needs hand-written `ComWrappers` | Rust |
| WinRT + Win32 binding | One crate, same metadata for both, `#[implement]` for COM callbacks | CsWinRT + CsWin32, two generators, trimming warnings | Rust |
| Autonomous build/debug | `cargo check` in seconds, precise compiler errors, no trimming surprises | AOT failures surface at publish time, slow loop | Rust |
| 0 % idle CPU | No GC, no finalizer thread, no tiered JIT timers | Background GC and timer threads wake occasionally | Rust |

SkiaSharp and WGPU are rejected: both pull a GPU backend into our process (vendor driver DLLs cost
25–40 MB of working set on their own) and both make us render the blur ourselves. With the visual
layer, **DWM is the render thread**: blur, clipping, shadows and compositing happen out of process
at the monitor refresh rate, and cost us zero RAM and zero CPU while static.

Fixed dependency policy (details in `RULES.md`): `windows` crate, `serde`/`serde_json`,
`rusqlite` with the `winsqlite3` feature (links the SQLite that ships in Windows, no C build),
`tungstenite` (sync WebSocket), `qrcodegen`, `webview2-com` (Phase 7 only). **No crate that needs a
C compiler. No tokio.**

---

## 2. Directory tree

```
Pilox/
├─ LICENSE  NOTICE.md         GPL-3.0; whose the parts are
├─ licenses/                  the texts of others' licences
├─ Cargo.toml                 single binary crate `pilox`
├─ rust-toolchain.toml        pinned toolchain; never edit without a reason
├─ build.rs                   writes the exe's resources: app.manifest, icon, version (no resource compiler)
├─ app.manifest               PerMonitorV2, UTF-8 code page, asInvoker, Win10/11 GUID
├─ docs/
│  ├─ ARCHITECTURE.md         this file
│  ├─ RULES.md                rules for the code, budgets
│  └─ UI_SPEC.md              shape, layout and motion of every view
├─ scripts/
│  ├─ measure.ps1             launches release exe, reports working set / private bytes / CPU delta
│  └─ verify.ps1              fmt + clippy + test + release build + measure, one exit code
├─ assets/
│  └─ remote/                 Pilox Remote phone app + PIN page (include_bytes!; the Phase 8
│                              assets/deck/ page was retired in Remote Phase 5A)
└─ src/
   ├─ main.rs                 arg fast-path (--hook), single-instance mutex, thread bootstrap
   ├─ app.rs                  App: island state machine, event dispatch, module registry
   ├─ event.rs                AppEvent enum, post_event() (the only cross-thread channel into T0)
   ├─ worker.rs               T2 job queue (MTA): blocking IO, WinRT async, SQLite
   ├─ platform/
   │  ├─ window.rs            surface HWND + hit-proxy HWND, class registration, wndprocs
   │  ├─ monitor.rs           monitor pick, DPI, anchor rect (notch / floating / bottom)
   │  ├─ hotkeys.rs           RegisterHotKey table, conflict reporting
   │  ├─ fullscreen.rs        game / presentation detection
   │  └─ tray.rs              Shell_NotifyIcon menu (settings entry point)
   ├─ render/
   │  ├─ compositor.rs        DispatcherQueue, Compositor, DesktopWindowTarget, visual tree
   │  ├─ clock.rs             T1 frame clock thread
   │  ├─ spring.rs            analytic spring (pure math, unit tested)
   │  ├─ island.rs            IslandGeometry: springs -> visuals + hit region
   │  ├─ theme.rs             theme table and brush recipes
   │  ├─ effects.rs           IGraphicsEffect implementations (Phase 2)
   │  └─ text.rs              D2D/DWrite content surfaces (Phase 2)
   ├─ modules/                one folder per feature, each implements `Module`
   │  ├─ media/  agents/  shelf/  deck/  clipboard/  game/  mic/  hud/
   │  ├─ creator/  reminders/  widgets/  notifications/  webdrawer/  tools/  taskbar/
   ├─ store/
   │  ├─ settings.rs          %AppData%\Pilox\settings.json (serde)
   │  └─ db.rs                %AppData%\Pilox\pilox.db (winsqlite3)
   └─ diag/log.rs             pilox.log, hard cap 2 MB
```

One crate, one exe. `pilox.exe --hook …` is the agent-hook client (Phase 8), so there is no second binary.

```rust
pub trait Module {
    fn id(&self) -> ModuleId;
    /// Register OS hooks only. Must not allocate more than 64 KB or start a thread that polls.
    fn start(&mut self, ctx: &Ctx) -> windows::core::Result<()>;
    /// Runs on T0. Must return in under 1 ms; push anything slower to ctx.worker.
    fn on_event(&mut self, ev: &AppEvent, ctx: &Ctx);
    /// Release every handle, COM object, thread and buffer the module owns.
    fn stop(&mut self);
}
```

---

## 3. Thread model

| Thread | Apartment | Owns | Wakes on | Rules |
|---|---|---|---|---|
| **T0 UI/Compositor** | STA (`OleInitialize`) | both HWNDs, `Compositor`, all visuals, all app state, hotkeys, OLE drag-drop, clipboard listener | window messages only (`GetMessageW`, blocking) | never blocks >1 ms; no file, network or SQLite calls; no locks |
| **T1 Frame clock** | none | nothing | an auto-reset event while idle; compositor vblank while animating | only calls `DCompositionWaitForCompositorClock` and `PostMessageW(WM_APP_TICK)`; never touches state |
| **T2 Worker** | MTA | SQLite connection, file IO, WinRT async calls, HTTP; as built also the media backend, the kept WARP device, the audio endpoint watch, the HUD backend (radios, WMI, power watch), the capture backend, the notification listener | `mpsc` job queue | results go back with `post_event` |
| **DWM** (out of process) | — | rasterization, blur, vsync | — | this is the real render thread |
| On-demand threads | per module | Deck server, ETW consumer, loopback audio, telemetry sampler | their own sockets/events | created on enable, joined on disable; never exist at idle |

Why the frame tick runs on T0 and not on a private render thread: a frame is ~10 property writes
(tens of microseconds). Keeping visuals and state on one thread removes every lock from the hot
path. T1 exists only so the tick still arrives as a posted message during modal loops
(`DoDragDrop`, tray menus), which run their own message pump.

Tick protocol:

```
T0: any spring retargeted        -> animating=true, SetEvent(wake)
T1: loop while animating         -> DCompositionWaitForCompositorClock(0, null, 100ms)
                                    if !tick_pending.swap(true) { PostMessageW(surface, WM_APP_TICK) }
T0: WM_APP_TICK                  -> tick_pending=false; dt from QueryPerformanceCounter;
                                    step all springs; write visual properties; update hit region;
                                    if all at rest { animating=false }   // T1 parks on `wake`
```

Cross-thread rule: the only way into T0 is `post_event(AppEvent)`, which boxes the event and posts
`WM_APP_EVENT` with the pointer in `lParam`. WinRT event handlers (they fire on thread-pool
threads) do nothing except build an `AppEvent` and post it.

---

## 4. Memory lifecycle and budget

Measured values (`scripts/measure.ps1`): **working set** 3 s after start, before the start-up trim
(fail > 60 MB), working set at rest after 10 s (≤ 45 MB), and **private bytes** after 10 s
(fail > 25 MB; the trim cannot hide private memory).

| Component | Lifetime | Working set |
|---|---|---|
| Rust runtime, 2 HWNDs, hotkeys, logger | process | ~3 MB |
| DispatcherQueue + Compositor + visual tree (system DLLs) | process | ~6–9 MB |
| DirectWrite + D2D factories (text and icons as glyph-outline geometry, no device) | process | ~1.5 MB |
| Media session manager (GSMTC; out-of-process WinRT, so the proxy/stub code is resident) | process | ~6 MB of shareable image pages before the startup trim |
| Artwork: WARP D3D11 device + composition graphics device + one 96 px surface + one badge surface (20 DIP in px) | Warm: while a media session has artwork or a source-app badge and has not rested (paused 60 s); the WARP device itself is kept once created and trimmed (ClearState, Flush, IDXGIDevice3::Trim) when the surfaces go | measured with the Music view open: 23.9 MB total |
| Audio endpoint watch (IMMNotificationClient + render IAudioEndpointVolumeCallback on T2) | process | event-driven, 0 CPU |
| Phase 4 listeners on T2: radios, WMI brightness events, effective-power-mode, capture endpoints + session events, notification probe | process, registered ~0.5 s after the start-up trim (`App::late_start`) so their initialisation pages are not part of the start-up peak | event-driven, 0 CPU |
| Tool overlays (snip, eyedropper): popup window, virtual-screen DIB section, memory DCs | Cold: hotkey → completion | one 32 bpp copy of the virtual screen (8 MB at 1080p) |
| **Idle total** | | **target ≤ 45 MB, hard fail > 60 MB (raised by the owner 2026-11-20, Step 3a)** |
| Expanded panel content (lists, thumbnails) | while panel open, freed on collapse + 5 s | ≤ 10 MB |
| SQLite page cache (`PRAGMA cache_size=-512`) | open on demand, closed after 30 s unused | ≤ 1 MB |
| Deck server, ETW session, loopback capture, OBS socket | while the feature is enabled | ≤ 6 MB each |
| WebView2 host objects (browser lives in separate processes) | while drawer open | ≤ 10 MB in-proc |
| **Active total** | | **hard fail > 65 MB** |
| **Recording (Step 3b, native 1080p)** | | **hard fail > 200 MB** working set and private, while recording only; at-rest, CPU and leak limits after Stop unchanged |

Lifecycle rules:

1. **Three tiers.** *Resident* (always loaded): window, compositor, springs, hotkeys, media listener,
   logger. *Warm* (loaded on first use, dropped when its reason goes): the artwork graphics device
   (while a media session has artwork), SQLite, thumbnails.
   *Cold* (loaded on explicit user action, dropped the moment it closes): WebView2, Deck server, ETW,
   OBS socket, loopback capture.
2. **Collapse trims.** 5 s after the island returns to compact, every module gets `AppEvent::Trim`
   and drops panel-only buffers; T2 then calls `SetProcessWorkingSetSize(h, -1, -1)` once. Start-up
   ends at rest in compact and is treated the same way (trim 5 s after the windows are shown), and
   releasing the artwork device also trims.
3. **No unbounded collection anywhere.** Every `Vec`/map that grows from OS events has a stated cap
   (clipboard 500 rows, notifications 200 rows, log 2 MB, shelf 64 items, lyrics cache 200 files).
4. **Images are never held at source size.** Decode straight to display size through WIC scaling.
5. **Drop order is explicit** for COM: visuals → brushes → surfaces → graphics device → compositor.
6. **Tick path allocates nothing.** No `Box`, `Vec`, `String`, `format!` or logging inside `WM_APP_TICK`.

---

## 5. Windowing, DWM and input

### 5.1 Two windows, not one

A single `WS_EX_TRANSPARENT` window cannot receive the hover that should end its own
transparency without a global mouse hook or a polling timer, and both violate the 0 % idle CPU
rule (a `WH_MOUSE_LL` hook also sits in the input path of every game). `WM_NCHITTEST →
HTTRANSPARENT` only passes clicks to windows of the same thread. So Pilox uses two top-level
windows owned by T0, both covering the same rectangle (the largest island state plus shadow margin):

| | **Surface window** | **Hit-proxy window** |
|---|---|---|
| Purpose | everything visible | everything interactive |
| Ex styles | `WS_EX_TOPMOST \| WS_EX_TOOLWINDOW \| WS_EX_LAYERED \| WS_EX_TRANSPARENT \| WS_EX_NOREDIRECTIONBITMAP \| WS_EX_NOACTIVATE` | `WS_EX_TOPMOST \| WS_EX_TOOLWINDOW \| WS_EX_NOREDIRECTIONBITMAP \| WS_EX_NOACTIVATE` |
| Style | `WS_POPUP` | `WS_POPUP` |
| Pixels | Composition visual tree | none (no redirection bitmap, nothing painted, so invisible) |
| Input | always click-through, for the OS and for every other process | receives input only inside its **window region** |
| Region | none | rounded-rect region equal to the current island outline, updated in the tick |

Result: the transparent bounding box never takes a click, the island outline takes exactly the
clicks inside it, there is no hook and no polling, and hover detection is the ordinary
`WM_MOUSEMOVE` + `TrackMouseEvent(TME_LEAVE)` pair. The proxy is also the `RegisterDragDrop`
target (File Shelf) and the clipboard-listener window.

Confirmed in Phase 1 on build 26340: the model works as designed (island takes input, the
transparent box does not, the proxy is invisible). One addition was required: a layered window
shows nothing until its layering mode is set, so the surface window calls
`SetLayeredWindowAttributes(surface, 0, 255, LWA_ALPHA)` once after creation; composition content
is unaffected by it.

Hit region per tick, only when the rounded outline changed by ≥ 1 physical pixel:

```rust
let rgn = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, 2 * r, 2 * r);
SetWindowRgn(proxy, rgn, false);        // the system owns rgn after this call; do not delete it
```

Phase 2 switches the outline to a continuous-curvature squircle (`CompositionPathGeometry`); the
region then comes from `CreatePolygonRgn` over the flattened path, cached per size.

### 5.2 Anchoring, DPI, monitors

* `app.manifest` declares `PerMonitorV2`; `SetProcessDpiAwarenessContext` is the fallback.
* All geometry is stored in DIPs (`f32`). Physical = `dip * dpi / 96`, rounded at the last step.
* Target monitor = primary by default, or "monitor under cursor" / fixed index from settings.
* **Notch mode:** top edge at `rcMonitor.top`, top corner radius 0, bottom corners rounded.
  **Floating mode:** 8 DIP gap below the top edge, all corners rounded.
  **Bottom mode (Phase 8):** mirrored on `rcMonitor.bottom`.
* Re-anchor on `WM_DPICHANGED`, `WM_DISPLAYCHANGE`, `WM_SETTINGCHANGE(SPI_SETWORKAREA)`.
  Both windows move together with one `DeferWindowPos` batch.
* Topmost is re-asserted on `EVENT_SYSTEM_FOREGROUND` (event hook, no timer).

### 5.3 Capture exclusion

`SetWindowDisplayAffinity(surface, WDA_EXCLUDEFROMCAPTURE)` on toggle, `WDA_NONE` to undo.
Applies to the surface window only (the proxy has no pixels). Setting persisted in `settings.json`.

### 5.4 Island state machine

```
Hidden ──show──► Compact ──pointer enter──► Peek ──click / hotkey──► Expanded(view)
   ▲                │  ▲                      │                          │
   └──Ctrl+Alt+H────┘  └────pointer leave─────┘◄──────Esc / click-away───┘
Compact/Peek ──module alert──► Alert(kind, ttl) ──ttl──► previous state
any ──fullscreen game──► GameStrip | Hidden      (per setting; proxy hidden while cursor is hidden)
```

Each state is a target `{width, height, radius, content_opacity}` in DIPs. Transitions only
retarget springs; nothing is ever set instantly, so interrupted hovers stay continuous.

---

## 6. API signatures

Rust signatures are for the `windows` crate. The exact crate version is pinned in `Cargo.toml`
and adapts wrapper details (`Option<HWND>`, `Result` shapes) to that version; the C ABI below
each block is canonical.

### 6.1 Windows

```rust
use windows::Win32::{Foundation::*, UI::WindowsAndMessaging::*, UI::HiDpi::*, Graphics::Gdi::*};

const SURFACE_EX: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0
    | WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_NOACTIVATE.0);
const PROXY_EX: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_NOACTIVATE.0);

SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
let hwnd = CreateWindowExW(SURFACE_EX, class, w!("Pilox"), WS_POPUP,
                           x, y, cx, cy, None, None, hinstance, None)?;
ShowWindow(hwnd, SW_SHOWNOACTIVATE);
SetWindowPos(hwnd, HWND_TOPMOST, x, y, cx, cy, SWP_NOACTIVATE | SWP_NOSENDCHANGING);

SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)?;     // 0x00000011; WDA_NONE = 0
GetDpiForWindow(hwnd) -> u32;
MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY) -> HMONITOR;
GetMonitorInfoW(hmon, &mut MONITORINFO { cbSize: 40, .. }) -> BOOL;
TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: 24, dwFlags: TME_LEAVE, hwndTrack: proxy, dwHoverTime: 0 });
RegisterHotKey(proxy, id, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, vk)?;
```

```c
HWND  CreateWindowExW(DWORD exStyle, LPCWSTR cls, LPCWSTR name, DWORD style, int x, int y, int w, int h,
                      HWND parent, HMENU menu, HINSTANCE inst, LPVOID param);
BOOL  SetWindowDisplayAffinity(HWND hwnd, DWORD affinity);
int   SetWindowRgn(HWND hwnd, HRGN rgn, BOOL redraw);
HRGN  CreateRoundRectRgn(int x1, int y1, int x2, int y2, int ellipseW, int ellipseH);
```

### 6.2 Composition (visual layer hosted in a Win32 window)

```rust
use windows::{core::*, System::DispatcherQueueController, UI::Composition::*,
    UI::Composition::Desktop::DesktopWindowTarget,
    Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions,
        DQTYPE_THREAD_CURRENT, DQTAT_COM_STA, Composition::ICompositorDesktopInterop}};

// T0, once, before Compositor::new(). Keep `controller` alive for the process lifetime.
let controller: DispatcherQueueController = CreateDispatcherQueueController(DispatcherQueueOptions {
    dwSize: size_of::<DispatcherQueueOptions>() as u32,
    threadType: DQTYPE_THREAD_CURRENT,
    apartmentType: DQTAT_COM_STA,
})?;
let compositor = Compositor::new()?;
let target: DesktopWindowTarget =
    compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(surface, true)?;
let root = compositor.CreateContainerVisual()?;
target.SetRoot(&root)?;

// Island body (Phase 1: solid fill).
let geometry = compositor.CreateRoundedRectangleGeometry()?;      // .SetSize / .SetCornerRadius / .SetOffset
let shape    = compositor.CreateSpriteShapeWithGeometry(&geometry)?;
shape.SetFillBrush(&compositor.CreateColorBrushWithColor(color)?)?;
let body     = compositor.CreateShapeVisual()?;
body.Shapes()?.Append(&shape)?;
root.Children()?.InsertAtTop(&body)?;

// Phase 2: backdrop sprite clipped to the same geometry.
let glass = compositor.CreateSpriteVisual()?;
glass.SetBrush(&effect_brush)?;
glass.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;
```

Property writes are committed by the compositor when T0 returns to its message loop; there is no
explicit `Commit`. The tick must therefore return promptly and never spin.

### 6.3 Frame clock

```rust
use windows::Win32::Graphics::DirectComposition::*;
// Returns WAIT_OBJECT_0 + count on a compositor tick, WAIT_TIMEOUT on timeout.
DCompositionWaitForCompositorClock(None, 100) -> u32;
// Ask DWM for the panel's full refresh rate on dynamic-refresh displays while animating.
DCompositionBoostCompositorClock(true)?;  /* … */  DCompositionBoostCompositorClock(false)?;
```

```c
DWORD   DCompositionWaitForCompositorClock(UINT count, const HANDLE* handles, DWORD timeoutMs);
HRESULT DCompositionBoostCompositorClock(BOOL enable);
```

Boost is switched on when `animating` goes true and off when it goes false. Without it a 120 Hz
laptop panel in dynamic-refresh mode composes at 60 Hz.

### 6.4 DWM backdrop attributes

```rust
use windows::Win32::Graphics::Dwm::*;
let on = BOOL(1);
DwmSetWindowAttribute(surface, DWMWA_USE_HOSTBACKDROPBRUSH /*17*/, &on as *const _ as _, 4)?;
// Whole-window system materials (used by the Web Drawer and widget windows, not by the pill):
let kind = DWMSBT_TRANSIENTWINDOW; // 3 = Acrylic, DWMSBT_MAINWINDOW 2 = Mica, DWMSBT_TABBEDWINDOW 4
DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE /*38*/, &kind as *const _ as _, 4)?;
let round = DWMWCP_ROUND; // 2
DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE /*33*/, &round as *const _ as _, 4)?;
```

`DWMWA_SYSTEMBACKDROP_TYPE` paints the entire window rectangle, so it cannot produce a morphing
pill. The pill's Acrylic and Mica looks are effect-graph recipes over
`compositor.CreateHostBackdropBrush()` (section 8), which is live, clipped to the island geometry,
and rendered by DWM.

---

## 7. Spring engine

Per-property damped harmonic oscillator, solved in closed form each tick. Exact for any `dt`,
unconditionally stable, identical motion at 60, 120 and 165 Hz.

```
m·x″ = −k·(x − target) − c·x′        y = x − target      ω₀ = √(k/m)      ζ = c / (2·√(k·m))
```

Given `(y₀, v₀)` at the start of the step and step length `t`:

* **Under-damped (ζ < 1):** `a = ζ·ω₀`, `ω_d = ω₀·√(1 − ζ²)`
  `y(t) = e^(−a·t) · [ y₀·cos(ω_d·t) + ((v₀ + a·y₀)/ω_d)·sin(ω_d·t) ]`
  `v(t) = e^(−a·t) · [ v₀·cos(ω_d·t) − ((a·v₀ + ω₀²·y₀)/ω_d)·sin(ω_d·t) ]`
* **Critically damped (|ζ − 1| < 1e−4):**
  `y(t) = e^(−ω₀·t) · [ y₀ + (v₀ + ω₀·y₀)·t ]`
  `v(t) = e^(−ω₀·t) · [ v₀ − ω₀·(v₀ + ω₀·y₀)·t ]`
* **Over-damped (ζ > 1):** `s = ω₀·√(ζ² − 1)`, `r₁ = −ζ·ω₀ + s`, `r₂ = −ζ·ω₀ − s`
  `C₁ = (v₀ − r₂·y₀)/(r₁ − r₂)`, `C₂ = y₀ − C₁`
  `y(t) = C₁·e^(r₁·t) + C₂·e^(r₂·t)`,  `v(t) = C₁·r₁·e^(r₁·t) + C₂·r₂·e^(r₂·t)`

```rust
#[derive(Clone, Copy)]
pub struct SpringParams { pub stiffness: f32, pub damping: f32, pub mass: f32 }

#[derive(Clone, Copy)]
pub struct Spring { pub value: f32, pub velocity: f32, pub target: f32, pub params: SpringParams }

impl Spring {
    /// Retarget. `value` and `velocity` are left untouched: this is the velocity preservation
    /// that keeps an interrupted hover continuous (C¹) instead of restarting from rest.
    pub fn set_target(&mut self, target: f32, params: SpringParams);
    /// Advance by dt seconds (caller clamps dt to 1/30). Returns true while still moving.
    pub fn step(&mut self, dt: f32) -> bool;
}

pub struct IslandGeometry { pub width: Spring, pub height: Spring, pub radius: Spring, pub content: Spring }
```

Rest rule: when `|y| < 0.05` DIP (0.002 for opacity) **and** `|v| < 0.5` DIP/s, snap `value =
target`, `velocity = 0`, report at rest. When all four springs rest, the clock parks.

"Dual" tuning: two parameter sets, chosen by direction at retarget time, velocity carried across.

| Preset | k | c | m | ζ | Character |
|---|---|---|---|---|---|
| `EXPAND` (growing) | 320 | 26 | 1 | 0.73 | ~3.6 % overshoot, settles in ~0.31 s |
| `COLLAPSE` (shrinking) | 380 | 39 | 1 | 1.00 | no overshoot, settles in ~0.25 s |
| `CONTENT` (opacity) | 600 | 49 | 1 | 1.00 | fades slightly ahead of the shape |
| `MAGNET` (tab indicator) | 500 | 36 | 1 | 0.80 | snappy, small overshoot |

Derived values: `radius_applied = min(radius.value, height.value / 2)`; `content` opacity is
multiplied by `smoothstep(0.6, 1.0, progress)` on expand so content never appears in a too-small shape.

Unit tests (pure math, no window): converges to target for all three regimes; a 1 s simulation
with dt = 1/60 and with dt = 1/120 ends within 1e−3 of each other; retarget at mid-flight keeps
velocity; never returns NaN for `dt = 0`; critically damped preset never crosses the target.

---

## 8. Visual effects

### 8.1 Liquid Glass (default theme)

As built (Phase 2, polished before Phase 3). Layer stack, bottom to top; everything above the
shadow is a child of one container clipped to the island outline (a rectangle clip plus four
nested corner or ear clips; the corner cutout is one of two prebuilt composition paths, circle
on the pill and squircle on the card, and is only transformed per frame, UI_SPEC §2):

| # | Layer | Recipe |
|---|---|---|
| 1 | Shadow | `DropShadow` blur 24 DIP, offset (0, 8), black 35 %, on a body-sized sprite whose mask is a live `CompositionVisualSurface` of a rounded-rectangle caster 1.5 px inside the body (LayerVisual shadows render their whole area black on this build) |
| 2 | Backdrop | `HostBackdropBrush → GaussianBlur(σ = 28, BorderMode::Hard) → Saturation(1.7) → Composite(tint #0B0B0D 60 %)`; no body layer (Phase 9.2a: the old #0B0B0D 88 % body hid the desktop). Two backdrop sprites, so a material change cross-fades (below) |
| 3 | Top sheen | one `CompositionLinearGradientBrush`: white 8 % at the top edge → 0 % at 35 % of the height |
| 4 | Edge band (rim) | a sharper backdrop (red `GaussianBlur(4)`, green + blue `GaussianBlur(8)`, isolated by `ColorMatrix` and recombined with `Composite(Plus)`, so colour fringes appear at backdrop edges) in four edge bands min(10 DIP, 0.14 × shorter side) wide, gradient masks 14 % at the edge falling to 0; no top band in Notch mode |
| 5 | Content | text, icons, (Phase 3) artwork; opacity driven by the `content` spring |
| 6 | Inner shadow ring | the stroke's geometries drawn again underneath it, 2.5 DIP inside the edge, black 14 % |
| 7 | Specular stroke | 1 DIP inside the edge: line geometries for the straight edges plus non-scaling stroked corner arcs (same curve as the clips) and ear arcs in Notch mode. Top edge, ears and top corners white 36 %; side lines an absolute-mapped vertical gradient (end points written per frame to span each line) from 36 % to 5 %; bottom corners and bottom edge white 5 % |

Measured contrast: body text 4.87:1 and secondary 3.25:1 over a white window, 17.99:1 / 8.67:1
over black (every theme ≥ 4.5:1 / 3:1, unit-tested).

Theme switch: every colour (body, tint, sheen, stroke stops, ring, role brushes) runs a
`ColorKeyFrameAnimation` from its current value, the shadow opacity a `ScalarKeyFrameAnimation`,
both 200 ms, created once and restarted per switch. A material change puts the incoming
backdrop sprite above the outgoing one and fades it in (`Opacity` 0 → 1); the outgoing one
stays opaque underneath and a `BooleanKeyFrameAnimation` on `IsVisible` hides it when the fade
ends, so the sharp desktop never shows mid-fade. The rim bands fade the same way. All of it
runs in DWM; nothing is on T1 or the tick path. Instant (properties set, animations stopped)
before the island is first shown and when Windows animations are off. Themes whose graphs
match (same recipe, blur and saturation; the tint is a brush parameter) share one compiled
material, so switching among them only animates colours.

Text and icons are vector shapes, not drawing surfaces: DirectWrite lays the text out and
`GetGlyphRunOutline` writes the glyph outlines into a D2D path geometry (factory only), shown as
composition shapes filled with theme brushes. No D3D or D2D device exists at idle (a WARP device
measured 27.5 MB idle, hardware 70 MB). Artwork needs a bitmap, so the composition graphics
device is Warm tier from Phase 3 (§9.1).

`GaussianBlur`, `Saturation`, `ColorMatrix`, `Blend`, `Composite`, `Border` are described to the
compositor by small Rust objects implementing `IGraphicsEffect` + `IGraphicsEffectD2D1Interop`
(`render/effects.rs`); there is no Win2D dependency. Every glass material is compiled once; a
theme switch only swaps brushes and colours. While the island is static our process does
nothing; DWM re-blurs only when the pixels behind change.

Fallbacks, chosen at startup and on `WM_SETTINGCHANGE`: transparency effects off, battery saver
on, or remote session → solid tint at 92 % opacity, no backdrop layers.

Limit: the composition effect graph has no displacement map and no custom pixel shaders, and it
rejects any transform of a backdrop input ("Backdrop brushes cannot be transformed"), more than
two blurred branches ("Effect is too complex") and non-tree graphs. So there is no lens
magnification and no per-channel scale: the edge band is a channel-split sharper backdrop, not
refraction. A true version needs `Windows.Graphics.Capture` plus a D3D11 pixel shader in our
process, which loads the GPU driver (+25–40 MB) and renders whenever the background changes. It
was specified as an opt-in "Ultra" setting and is, since 2026-12-23, the default (next).

**The real glass (owner-approved 2026-12-23: default on, over the idle budget while it shows).**
`platform/lens.rs` runs one thread with a hardware D3D11 device (no WARP), a capture of the
island's monitor and a flip-model composition swap chain the size of the island's window. T0 wraps
the chain in a composition surface and shows it above the plain material, which then hides with the
rim bands and the outline (the shader draws its own). `assets/shaders/lens.hlsl` (compiled by
`scripts/shaders.ps1`; the .cso files are committed and embedded): signed distance to the outline,
ears included → a convex squircle bezel (0.42 × the shorter side, at most 26 DIP) → Snell refraction
(n = 1.5) along the edge normal, channels split ±7 % → a light frost on the flat part (0.15 × the
theme's blur) → a tint that thickens over a bright desktop → rim light and sheen whose direction
follows the body's width and the pointer.
* T0 → lens: `Look` in a seqlock of atomics plus one event, so the tick stays lock-free and
  allocation-free; `render_frame` sends it before it writes the visuals.
* Sleeping: the lens wakes for a capture frame, a new `Look` or stop. Windows reports the island's
  own area as changed after every present although the window is excluded, so the GPU compares each
  capture with the last one (an occlusion query) and draws nothing when they are equal.
* Lifetime (`app/glass.rs`): runs while a glass theme's island is on screen; a tucked island ends it
  after 2.5 s; T2 joins the thread. Not in the game strip (a capture would cost the game frames),
  High Contrast, or when §8.1's fallbacks apply. A failure shows the plain material and is retried
  after 10 s at the earliest.
* The surface is excluded from capture while a lens runs, or the glass would show itself: the
  island is missing from screenshots, recordings and shares. Frames stay in GPU memory.
* Off: Settings › Island › Real Liquid Glass (`real_glass`). `--lens-still` keeps the first look and
  lifts the exclusion, for screenshots. In a test instance `--film <window>` makes the glass look at that window
  instead of the screen, so that it stays live and may be photographed, and `--dpi <n>` draws everything for that
  scale (`scripts/readme_shots.ps1`). Gate: `scripts/lens.ps1`.
* The dock and the Settings window have lenses of their own; those windows are excluded from capture
  meanwhile, like the island. A lens takes the desktop around its window again when the window moves.
* **One of everything** (round 5): all lenses and the widgets' panes share one device (`Core::lease`; a
  device costs about 25 MB with Intel's driver, and one more lens starts in about 7 ms) and one
  recording per screen (`platform/feed.rs`). A mutex the lens threads take around a draw keeps their
  states apart; T0 only asks `warm()` with a try-lock. Each lens keeps only the part it shows.
* **Pace** (`platform/pace.rs`): how often the glass looks at the screen fits the PC: about 30 times a
  second with graphics that share the CPU's memory or on battery, 60 with a card of its own on mains,
  0.6 of that for the heavily frosted Settings window, always a whole number of refreshes; half and a
  quarter of it when a look takes over 20 % of the time between two. Pilox's own motion is not
  affected. The answer of a comparison is awaited asleep, not spinning.
* A blur wider than 5.3 px goes on at quarter size (`blur_plan`); flat glass skips the bending maths; the
  plain material under a lens is hidden, or DWM would go on blurring it.
* **Behind a full-screen app** every lens and the widgets' clocks stop; the app is noticed by the
  foreground hook and by explorer's `ABN_FULLSCREENAPP`, for which the proxy window is an appbar without
  a place (a video that goes full screen in the front browser changes no foreground). Gate:
  `scripts/pause.ps1`.
* **Clear desktop widgets** (round 4: `platform/panes.rs`, `app/panes.rs`): one more thread with one
  device and a pane (swap chain) per Clear widget, built from the lens's parts (`Core`). It captures
  the shell's desktop window (`Progman`: wallpaper and icons), not the monitor. So the widgets stay
  in screenshots, windows in front of them are not in the glass, and a still desktop sends no
  frames. With "Keep above windows" on, those windows are what lies behind: then it captures the
  monitor, leaves the widget layer out of captures and compares pictures, like the island. A pane
 
  swells up when it appears, glides with its widget (`GLIDE_CURVE`, shared with the layer) and is
  lit by the pointer. It runs with `real_glass` on, transparency allowed and no full-screen window
  over the widgets, whatever the island's theme is; without it Clear is the bare face. The thread
  ends after the fade-out: its device has to outlive the pictures. Gate: `scripts/widgetglass.ps1`.
* Intel's driver leaves one event handle behind per shader whenever a device that drew is closed
  (shown by a test program without Pilox code). Every lens start therefore costs about 3 handles for
  the life of the process; keeping an idle device instead costs 26 MB.
* **Widgets at rest** (round 6, `Rest` and `Stage` in `platform/panes.rs`): a widget's glass is there all day,
  so the graphics device goes once nothing has moved behind or on the panes for 5 s. A software device
  (WARP, `Kind::Still`) makes the same picture once (at most 2 of 255 apart), lets go of everything but
  the finished panes, and a recording that keeps one pixel (`feed::Watch`) hears of every change on the
  desktop. A single change is drawn there (about 12 ms of CPU a pane); anything that moves (a drag, the
  pointer's light, a new pane) or five changes in 10 s bring the chip back, since moving glass on the
  CPU takes several cores (4.7 s of CPU for one 0.9 s swell of three panes, 0.03 s on the chip). Each
  time the chip is needed again soon the wait doubles, up to 5 min, because of the driver's handles.
  The driver returns its memory about 8 s after the device closed.
* **Displays that change** (round 6): the recording starts again when the picture's size changes; a lens
  knows its monitor, not only its layout; past a monitor's edge the last row or column goes on. A lost
  device is heard of at rest too (`RegisterDeviceRemovedEvent`).
* **Where there is no glass** (`lens::refuse`): no graphics driver (Microsoft's software adapter), or a
  Windows that frames every recording in yellow (Windows 10). The plain material stays, and nothing is
  tried again until the displays change.

### 8.2 Acrylic recipe

* **Acrylic:** `HostBackdrop → GaussianBlur(σ = 30) → Saturation(1.25) → Blend(tint 60 %, luminosity)` + 2 % noise surface (64×64, tiled).

### 8.3 The theme set (Phase 9.2a)

| Theme (id) | Material | Edge top → bottom | Text / secondary | Accent |
|---|---|---|---|---|
| Liquid Glass (`liquid-glass`, default) | glass σ 28, sat 1.7, tint `#0B0B0D` 60 %, rim, ring | white 36 % → 5 % | white 95 % / 66 % | white |
| Clear (`clear`) | glass σ 18, sat 1.9, tint `#0B0B0D` 57 %, rim, ring | white 44 % → 5 % | white 100 % / 72 % | white |
| Dark (`dark`) | glass σ 28, sat 1.7, tint `#141416` 80 %, no rim | white 16 % → 6 % | white 92 % / 58 % | white |
| Black (`black`) | `#000000` opaque | none | white / 62 % | white |
| Graphite (`graphite`) | `#2C2C2E` opaque | white 8 % | `#F2F2F7` / 62 % | white |
| Acrylic (`acrylic`) | §8.2 | white 20 % → 8 % | white 94 % / 64 % | white |
| Tide (`tide`) | glass, tint `#0A2540` 64 %, rim, ring | `#BFE4FF` 40 % → `#7CC8FF` 6 % | white 96 % / 66 % | `#7CC8FF` |
| Dusk (`dusk`) | glass, tint `#22123F` 63 %, rim, ring | `#E2D4FF` 40 % → `#C3A6FF` 6 % | white 96 % / 66 % | `#C3A6FF` |
| Ember (`ember`) | glass, tint `#3A1418` 63 %, rim, ring | `#FFD9C2` 40 % → `#FFB38A` 6 % | white 96 % / 66 % | `#FFB38A` |

The tint alphas are the contrast floor: white text must hold 4.5:1 over a white window, which
caps how much desktop the lightest glass (Clear) can let through. Saved ids of removed themes
map to the nearest one (`theme::LEGACY_IDS`: mica → dark, matte-black → black, candy-glass and
lavender → dusk, rose, peach and sakura → ember).

A theme is a plain `struct Theme` of colours and recipe flags in a `const` table. Switching a
theme animates colours on the existing brushes and cross-fades the material (§8.1); no visual
is recreated.

### 8.4 Micro-interactions

* **Waveform:** WASAPI loopback (`IAudioClient` with `AUDCLNT_STREAMFLAGS_LOOPBACK`, event-driven)
  on an on-demand thread (`platform/audio.rs`), only while media is playing **and** the compact
  waveform is visible (the Music view has no waveform), kept 1.5 s past a hide so expand/collapse
  does not restart it, stopped at once when playback stops. Six Goertzel bands over a Hann
  window, 15 blocks per second; after draining the buffer the thread waits 30 ms before listening
  to the device event again (the device signals every ≤ 10 ms; the 200 ms buffer holds the audio),
  and a set of levels that moved less than 0.03 is not handed off. Bars are not CPU springs: each
  bar's `Scale` has an implicit composition animation (70 ms ease), so a band update is one
  property write per bar that moved and DWM interpolates (G3: 0.3–0.8 % of one core). If loopback
  is unavailable, bars run a seeded looping key-frame pattern, also evaluated by DWM.
* **Album-art colour:** the 96 px decode is box-filtered to 32×32 (no second decode); 12-bin hue
  histogram weighted by `saturation × value`; take the peak bin's mean colour; raise or lower
  lightness until contrast against the island body is ≥ 3:1. Result tints the scrubber and
  waveform; greyscale art keeps the theme accent.
* **Magnetic tabs:** selection indicator is a `MAGNET` spring toward the hovered tab centre; the
  hovered tab's glyph is pulled toward the cursor by `clamp((cursor − centre) × 0.25, ±6 DIP)`.

---

## 9. Modules

Format: **APIs** · **Flow** · **Lifecycle** · **Limits**.

**1. Media controller and lyrics** (Phase 3)
APIs: `GlobalSystemMediaTransportControlsSessionManager.RequestAsync`, `SessionsChanged`,
`CurrentSessionChanged`; per session `MediaPropertiesChanged`, `PlaybackInfoChanged`,
`TimelinePropertiesChanged`; `TryTogglePlayPauseAsync`, `TrySkipNextAsync`,
`TryChangePlaybackPositionAsync`; thumbnail via `IRandomAccessStreamReference` → WIC.
Flow: handler → `AppEvent::Media*` → T0 updates view. Position is interpolated
(`Position + (now − LastUpdatedTime) × rate`); a 1 Hz timer runs only while the scrubber is visible.
Lyrics: T2 fetches `https://lrclib.net/api/get` (artist, track, album, duration) through
`Windows.Web.Http.HttpClient`, parses LRC `[mm:ss.xx]`, caches to `%AppData%\Pilox\lyrics\`.
The next line is scheduled with a one-shot timer to its timestamp; no polling. A local `.lrc` next
to the file wins when the source exposes a path.
As built: the GSMTC objects live on T2 (`modules/media/backend.rs`); handlers post a `Signal`, T0
forwards a `Refresh` job, T2 composes a snapshot (track text capped at 64 characters, status,
timeline) and, on a new track, reads the thumbnail and decodes it with WIC straight to 96 px.
Transport commands run on T2. The track text is re-shaped only on a snapshot, never in the tick.
Lifecycle: resident listener; artwork and lyrics replaced per track; the artwork device is Warm.
Limits: LRCLIB is an outbound request containing track metadata, so it is an explicit setting
(the Lyrics tile in Settings, `"lyrics": true` in settings.json; off by default); the cache file
name is a hash, never the track text. GSMTC exposes no file path, so the "local .lrc" case does
not arise. Source-app badge: T2 reads the session's `SourceAppUserModelId`, resolves it through
`shell:AppsFolder\<AUMID>` (or the search path for a bare `.exe` name), and asks
`IShellItemImageFactory` for the icon at the badge's pixel size; the last app's icon is kept
(one entry). Volume bar: the default render endpoint's `IAudioEndpointVolume` lives on T2 with
its callback (`platform/endpoint.rs`), shared with the Phase 4 HUD and Controls slider.
As built (Phase 4 hardening): the shell lookup of the badge runs in a short-lived child process
(`pilox.exe --icon <px> <aumid>`, pixels on its stdout; `platform/appicon.rs`), because the
AppsFolder namespace and icon caches it loads stayed in Pilox for the process lifetime (+2.5 MB
private, 40 GDI objects, measured). A session paused for `REST_AFTER_MS` (60 s) while the
Music view is not on screen gives its artwork and badge surfaces back and the pill shows the
clock alone (`media::rest_decision`, one one-shot window timer); play, a track change or the
Music view brings them back from the kept 96 px pixels (no new decode). The media module starts
when the windows are shown, so a session present at start-up adds nothing to the first frame.
`--media-source <text>` (test aid) limits the module to sessions whose app id contains the
text; every script passes it, so no gate sees the owner's media.

**2. AI agents monitor** (Phase 8)
APIs: named pipe server `\\.\pipe\pilox.agents` (overlapped, 0 CPU while waiting);
`pilox.exe --hook` client; `ReadDirectoryChangesW` for log tails.
Flow: hooks in Claude Code's `settings.json` and Codex's `hooks.json` (the same shape; the events are
in `connect.rs`) run `pilox.exe --hook claude|codex`, which reads the hook JSON on stdin and writes
one line `{agent, session, cwd, pid, state, detail, plan}` to the pipe. States: Thinking / Running
`<tool>` / Needs approval / Needs input / Done / Idle. `plan` (`plan.rs`) is what a task-list tool
did (TodoWrite, TaskCreate, TaskUpdate, Codex `update_plan`, the Claude desktop app's list): step
states only, never a step's text. The session keeps the list and shows done / all; without a list
it only shows that it works. A session quiet for 60 s whose process ended leaves the table. Codex
runs new hooks only after its owner trusts them once (`/hooks`). Other CLIs use
the same one-line protocol or a configured log file tail.
Focus: walk the parent chain of `pid` to the first process owning a visible top-level window, then
`SetForegroundWindow` (allowed because the click on the island was the last input event).
Lifecycle: pipe is resident; session table capped at 32.
Who may speak: the pipes' DACL grants the current user alone and remote clients are refused. The other way
round, the hook client talks only to a server that is this same exe (`pipe::served_by_pilox`): while Pilox is
closed the names are free, and another program could take them and answer "allow". A permission request
(`\\.\pipe\pilox.ask`) is asked on the island's card only when the card shows all of the command
(`hook::MAX_COMMAND`, `AskCard::whole`); otherwise the agent's own prompt asks.
Limits: installing hooks edits the user's `~/.claude/settings.json`, so it is a button the user
presses, never automatic. Windows Terminal tabs cannot be selected from outside; only the window is focused.

**3. File shelf** (Phase 5)
APIs: `OleInitialize`, `RegisterDragDrop(proxy)`, `IDropTarget`, `IDataObject` (`CF_HDROP`,
`FileGroupDescriptorW`), `SHCreateItemFromParsingName`, `IShellItemImageFactory::GetImage`,
`SHCreateShellItemArrayFromIDLists` → `BindToHandler(BHID_DataObject)`, `DoDragDrop`,
`IDropSource`, `IDragSourceHelper`.
Flow: drag enters the proxy → shelf view expands; drop stores a PIDL per item (a reference, no
copy). Thumbnails are produced on T2 at 48 px. Drag-out builds a shell data object from the PIDLs.
Lifecycle: shelf list persisted as paths; thumbnails dropped on collapse.
Limits: virtual items with no file-system path (browser images, mail attachments) cannot be
referenced after the source app exits, so those are spooled to `%AppData%\Pilox\shelf\` at drop time.
As built (Phase 5): `platform/dragdrop.rs`. The drop target only reads the data during `Drop`
(CF_HDROP paths, or FileGroupDescriptorW + FileContents read into memory, 64 MB per drop) and
posts it; T2 stores paths (no copy) or spools virtual items under `shelf\` (unique names, only
files Pilox spooled are ever deleted). Items are stored as paths in `pilox.db` (cap 64) and the
drag-out rebuilds PIDLs from them (`SHParseDisplayName` -> `SHCreateShellItemArrayFromIDLists`
-> `BHID_DataObject`, `IDragSourceHelper::InitializeFromWindow`, `DoDragDrop` run by the window
procedure outside any app-state borrow, `Reply::DragOut`). Thumbnails (48 px) come from the
shell in a child process (`pilox.exe --thumbs <px>`, like the media badge) for the visible page
only and live on the Warm artwork device until the collapse trim. While a drag is over the
island the proxy region is the island's rest outline (`Island::rest_frame`). Right-click
removes an item. The scripted gate feeds the registered target a shell data object
(`simulate_drop`, the same OLE calls); the drag-out is a manual check.

**4. Wi-Fi files and PC Deck** (Phase 8)
APIs: `std::net::TcpListener` bound to the chosen LAN adapter address (never `0.0.0.0`), random
port; `tungstenite` for WebSocket; `qrcodegen` → composition surface; `SendInput`.
Flow: user enables → server thread starts → QR encodes `http://<lan-ip>:<port>/pair#<PIN>`, the PIN page.
Pairing (`deck/pairing.rs`): open for 5 minutes after the remote was turned on, its code was shown or a new
code was made (403 otherwise, and no PIN is looked at). Five wrong PINs lock it for a minute and replace the
PIN. The right one is not enough: the phone's thread waits up to 45 s while the island's card asks the owner,
and only Allow gives the phone a random id and a 256-bit key of its own; Deny replaces the PIN. The phones are in
deck.key (`store/deck_key.rs`, at most 16), listed in Settings › Remote › Phones, and each can be removed: its
key is gone at once, its Remote socket is told `bye unpaired` and its other connections are cut off, while the
others notice nothing. New code replaces the PIN alone. A request whose Host header is not the server's own
address, or a connection whose Origin is not, is refused (400), so no website can reach the remote under a name
of its own.
**The sealed connection** (`deck/seal.rs`, `assets/remote/seal.js`). A page from plain HTTP cannot use TLS, nor the
browser's `crypto.subtle`, so each WebSocket is encrypted inside, with standard parts in a standard order:
* In the open: phone `[1, id (8), X25519 public key (32)]`, PC `[1, X25519 public key (32)]`, both keys fresh for this
  connection. An id of zeros wants to pair.
* Salt = SHA-256("pilox remote 1" + both messages). HKDF-SHA-256 over the phone's key (zeros to pair) and the
  agreed X25519 secret gives one ChaCha20-Poly1305 key per direction (`" phone"`, `" pc"`). The nonce counts the
  messages, so one that is changed, repeated, moved or left out does not open, and the connection ends.
* Then one sealed message per WebSocket message: the text or bytes and one byte that says which. The phone's first
  is its purpose, which proves its key; until then it is a stranger that gives way (`make_room`). The PC answers
  `{code}`. A phone that is not paired is closed with 4401, the same for an unknown id and a wrong key.
The PC uses Windows' own implementations (`platform/crypto.rs`; ChaCha20-Poly1305 needs Windows 11, and the remote does
not start without it); the page has its own, checked by `scripts/seal.mjs` against the RFCs' examples and OpenSSL. A
third one in the scripts (`scripts/sealed.ps1`) checks that both follow this text.
What it gives: whoever records the network learns when and how much is sent, a phone's id, and nothing else, also
when a key is found out later. What it cannot give: the page itself comes over plain HTTP, so somebody who can
*change* the network's traffic (not only read it) could hand the phone another page while it loads. Settings says so.
Public networks: a start there is refused, and a running remote whose network has become public turns off
after a second look 5 s later (`net_move`).
Routes: plain HTTP serves the phone app's own files (`/`, `/pair`, `/seal.js`, manifest, service worker, icons), which
hold no secret, and `/ws`; nothing else, and only GET. Everything a phone says or gets goes through sealed
connections on `/ws` (below), each opened for one purpose (`seal::Open`): `remote` (messages, pictures), `pad`,
`mirror`, `audio`, `upload` (one file, streamed to `Downloads\Pilox`), `file` (one file the user explicitly shared)
and `pair`. Trackpad frames are binary `[kind u8, dx i16, dy i16]`, coalesced per 8 ms into one
`SendInput`. Media and launcher commands reuse modules 1 and 14.
Lifecycle: cold. Disable or 10 min without a client → listener closed, threads joined.
Limits: no HTTPS on the LAN (a self-signed certificate would break the phone-camera flow and the browser's
sockets); see above for what is sealed instead; first run triggers the Windows Firewall
prompt; injected input cannot reach elevated windows.
As built (Pilox Remote Phase 1, 2026-12-07), upgraded in place, same module, key, QR code,
firewall rule and adapter logic:
* Port: settings.json `deck.port` (default 47820, below the dynamic range) so the phone's
  home-screen app keeps its address; when it cannot be bound that start takes a port the OS
  picks (the QR code shows it) and the setting stays. Scripted runs keep an OS-picked port.
* The app's files are embedded, `no-cache` with an ETag hashed at compile time (304 when current); nothing is written
  to disk. Remote Phase 5A (2026-12-15) removed the classic page, its event stream and every POST route.
* The `remote` connection (`deck/proto.rs`, at most 4 sockets, 1 KB messages, JSON text): phone `hello {v}`
  first, `sub {tab}`, `ping`, `cmd {id, op, arg}` (Pilox Remote's own commands, or a shared action
  through `remote::parse_action` and the two-tap power guard: media, volume, mute, brightness,
  Focus start / pause / resume / end, Lock, Display off, Sleep); PC `welcome {v, pc}`, `state {tab, data}`, `ack {id,
  code}`, `pong`, `bye {reason: off | unpaired | version}`. Each socket's thread waits on the
  socket, its wake event and the server's stop (no polling; it ends a phone silent for 60 s).
  T0 keeps one list of Remote sockets; a socket carries the tab it has open, and T0 builds a
  tab's state only while some socket has it open (Phase 1: Home = the app's snapshot, the other
  tabs `null`). A removed phone's sockets are told `bye
  unpaired`; a new PIN alone (pairing lockout) keeps them. The page closes its socket while it
  is hidden.
* Remote Phase 2 (Home): Pilox Remote's own commands (`proto::remote_cmd`: `media/seek-to`,
  `island/theme`, `island/game`, `island/hide`, `reminder/done`) are parsed before the classic
  actions and are never `POST /api/*` routes; protocol version 2. Home's state adds the player
  name, the island (themes, theme, Game-Gate, hidden), Focus's set length and break, and the
  next reminder; T0 also publishes after theme, lyric offset, game mode and hide changes that
  arrive as window messages. The song's lyrics go in their own `lyrics` message to sockets on
  Home only, built and sent when the song, status, offset or line count changes (at most 300
  lines); the phone moves the highlight on its own clock.
* Remote Phase 3 (Control): no new socket. Trackpad = a `pad` connection (5-byte frames,
  coalesced 8 ms), Live Screen = a `mirror` connection, each opened by the page only while
  its mode is on screen. Keys are `cmd`s on the `remote` connection (`proto::key_cmd`, protocol version 3):
  `key/press <name>` from a fixed allowlist (`trackpad::Combo`: Esc, Enter, Win+D, Alt+Tab,
  Ctrl+C/V/Z, each pressed and released in one SendInput), `key/back <1..64>` and `key/type
  <text>` (no control character, 16 bytes per command, KEYEVENTF_UNICODE with no modifier, so
  text never forms a shortcut); injected on the socket's own thread, never logged as text, never
  `POST` routes. Every SendInput path in `platform::input` (trackpad batches included, which had
  no guard before) passes one gate that refuses tests and scripted runs. A trackpad socket that
  ends with a button down releases it (`trackpad::Held`).
* Remote Phase 4A (Apps): protocol version 4, still only `cmd`s on the `remote` connection (`proto::apps_cmd`,
  never `POST` routes). The phone names only what the PC published: outputs, pinned apps and
  catalog apps by a key (`deck::apps::key`, 8 hex digits of FNV-1a over the PC's own endpoint
  id or target; never sent the path), mixer rows by process id, macros by an allowlisted id
  (`apps::Macro`, 19 entries; six tiles in settings.json `deck.macros`, normalised on load).
  T0 sends the socket threads an `AppsIndex` (the keys, pids and icons it just showed, through
  a channel like the artwork); a command naming anything else is 404 (409 for a pin the list
  cannot take) before T0 sees it. Macro keys run on the socket thread through the injection
  gate (`Combo` gained Ctrl+X, Win+Tab, Win+E, Win+Shift+S, Ctrl+Shift+Esc, reachable only
  through macros; `key/press` still names only the Control tab's seven), Sleep Display and
  Lock through the two-tap power guard, the rest on T0. Lifecycle: the first socket on Apps
  starts the per-app mixer on T2 (`platform::sessions`: the default output's
  `IAudioSessionManager2`, a new-session notification and one `IAudioSessionEvents` per
  session, `ISimpleAudioVolume` writes tagged with Pilox's own context GUID so they are not
  echoed), reads the outputs, the pinned apps' running state (a process snapshot, `.lnk`
  targets resolved) and their icons (the shell's icons at 96 px in the existing helper
  process, PNG in memory, sent for a `pic` message). The last socket
  leaving (another tab, close, hidden page, Remote off) stops the mixer (every registration
  undone, COM released) and drops every list and icon. The Add sheet's catalog (common apps +
  Start menu shortcuts + Start's All apps, read in a `pilox.exe --apps` child so the
  AppsFolder namespace never loads in Pilox; Store apps pin as `shell:AppsFolder\<AUMID>`;
  at most 300) is read on T2 when a phone asks and sent in a `catalog`
  message to phones on Apps. Scripted runs edit the pinned list and the tiles in memory only
  and ack-and-log launches, output, mic, mixer writes and app macros.
* Remote Phase 4A.2 (protocol version 5): `mixer/solo <pid>` / `mixer/unsolo` (T0 plans the
  mute changes with the pure `apps::solo_plan` / `unsolo_plan`; the Solo and the states it
  saved stay in `DeckModule.solo` across visits, dropped when the remote turns off) and
  `win/focus <window>` (a handle the PC published). While a phone has Apps open, the proxy
  window is a shell hook window (`RegisterShellHookWindow`; deregistered when the last phone
  leaves): window created / destroyed / activated messages, settled 600 ms, re-read the open
  windows (`appbar::running_apps`, now with pid and title) and the pinned apps' running
  state, whose Store apps are matched by the AppUserModelID of the windows' processes
  (`procs::app_user_model_id`). `appbar::bring_to_front` runs on T2: restore, SetForegroundWindow,
  and when Windows' foreground lock refuses, once more with T2's input attached to the
  foreground thread for the call; no input is injected.
* Remote Phase 4B (Transfer, protocol version 6): `clip/send <text>`, `clip/pull` and `url/open
  <link>` on the `remote` connection (`proto::transfer_cmd`, pure checks in `deck/transfer.rs`). Only these two text-carrying commands may exceed the 1 KB message limit, up to a 160 KB
  frame (the socket's read buffer stays at 4 KB). Send: at most 64 KB of UTF-8, no NUL, not
  blank, LF made CRLF; T0 sets it as Pilox's own clipboard write. Pull: the connection thread
  posts a one-shot channel and waits at most 1.5 s (T0 never waits); T0 reads only text
  (`clipread::read_text`), never content a password manager marked private (403), 204 without
  text, 413 over 64 KB (never cut), 409 busy; the text rides on the `ack`. Open URL: `http` or
  `https`, a host (letters, digits, `-`, `.`, bracketed IPv6) and optional port, no user part,
  printable ASCII without space or `"<>\^`{|}`, at most 2 KB; T2 opens it (`appbar::shell_open`).
  Files: the phone sends each file on an `upload` connection of its own (`deck/files.rs`, in 64 KB
  pieces, cap `deck.upload_cap_mb`, names refused rather than repaired, " (2)" for a taken
  name); the answer names the saved file, every saved file gets the Internet zone mark
  (`:Zone.Identifier`, ZoneId=3), and a request that fails deletes all of its files. T0 keeps
  the last 8 received names while the remote is on. The Transfer state (folder label, cap,
  received, the shelf files shared for a `file` connection) is built only while a phone has Transfer
  open. Scripted runs keep Send's text in a stand-in (`DeckModule.test_clip`) that Pull reads,
  open no link and save uploads in the test folder. No polling anywhere; text, links and file
  names are never logged.
* Remote Phase 4B.2 / 4B.3 (Send to phone, protocol versions 7 and 8): Settings › Remote picks
  files on the PC (`filepick::open_files`, multi-select, its own STA thread); `transfer::Offers`
  on T0 (ids from 1, never reused in a run, repeats skipped, at most 64) outlives the remote going
  off and on; sizes and existence are read on T2. Every Remote socket is told `offer {files}`
  (id, name, bytes); a `file` connection serves by id. An open page saves each offered file itself, one
  download per file 400 ms apart; files offered while it was closed are only listed.
* Remote Phase 5B (System, protocol version 9): `sys/mute|night-light|keep-awake 0|1`,
  `reminder/add <unix ms> <text>` (422 without a time, an hour in the past or over a year ahead;
  413 over 120 characters) and `power/restart|shutdown` behind the two-tap guard (a confirm
  sooner than 700 ms after the arm is refused, 425); pure checks in `deck/system.rs`, T0 side in
  `app/remote_system.rs`. The telemetry sampler also runs while a phone shows System (1 s,
  network and thread count, never GPU temperature) and stops when none does; GPU name / VRAM
  (DXGI, the adapter with the most dedicated memory) and installed RAM are read once a run on
  T2. The CPU pill (`cpu {pct}`) comes from GetSystemTimes on T0 every 2 s (window timer 31) only
  while a phone shows Home, Apps or Transfer. Keep Awake is `platform::power::KeepAwake` (a
  System + Display power request, released when turned off, the remote off or exit);
  Restart / Shutdown are `platform::power::end_session` (ExitWindowsEx, planned, never forced),
  refused in scripted runs and tests. Screen time is event-driven (GUID_CONSOLE_DISPLAY_STATE and
  WTS session lock / unlock on the proxy window), resets at midnight and is saved into
  settings.json on T2 at lock and exit (never in a scripted run). A page of version 8 is told
  `bye version` and reloads.
* Limit: plain HTTP, so Chrome installs no app and runs no service worker; "Add to Home screen"
  makes a shortcut that opens in a tab. A real install needs a secure origin (the phone's
  "insecure origins treated as secure" flag set to the fixed address, or a later HTTPS phase).

**5. Clipboard history** (Phase 5)
APIs: `AddClipboardFormatListener(proxy)`, `WM_CLIPBOARDUPDATE`, `CF_UNICODETEXT`, `CF_HDROP`,
`CF_DIBV5`; SQLite via `winsqlite3`.
Flow: on update T0 reads handles quickly, T2 hashes, de-duplicates and inserts. Images go to
`%AppData%\Pilox\clip\<hash>.png`; rows keep the path and a 64 px thumbnail.
Lifecycle: DB opened on demand; cap 500 unpinned rows and 64 MB of image files, oldest evicted.
Limits: entries carrying `ExcludeClipboardContentFromMonitorProcessing` or
`CanIncludeInClipboardHistory = 0` (password managers) are never stored.
As built (Phase 5): `platform/clipread.rs` reads one change on T0 (owner check, the two
exclusion formats plus "Clipboard Viewer Ignore", then CF_HDROP > CF_UNICODETEXT (<= 1 Mi
units; larger is skipped, not cut) > CF_DIBV5/CF_DIB (<= 8192 px edge)) and hands the bytes to
T2 (`modules/clipboard/backend.rs`): FNV-1a hash per kind, upsert (a re-copy moves the row to
the front), images as `clip\<hash>.png` (WIC) with a 64 px centre-cropped premultiplied
thumbnail BLOB, eviction (`db::evict`, pure: 500 unpinned rows, then oldest unpinned images
while all image files exceed 64 MB; pinned rows count but stay). The view asks for at most 60
rows (dropped on the collapse trim); its three visible thumbnails are surfaces of the Warm
artwork device. Click copies back (images decoded from the PNG at full size only for the write),
right-click pins, the search field (text input below) filters with LIKE (wildcards escaped),
Up/Down select and Enter copies the selection back and pastes it into the window that had the
focus (`SetForegroundWindow` + `SendInput` Ctrl+V, only on that key press).
`pilox.db` (`store/db.rs`) is SQLite through `platform/sqlite.rs`: the system `winsqlite3.dll`
declared with `raw-dylib` (rusqlite 0.37 has no `winsqlite3` feature any more). WAL,
`cache_size=-512`, `user_version` migrations; opened on demand on T2, closed 30 s after its last
use (the worker's receive times out only while it is open). At start-up the shelf and reminder
lists are read only when the file exists, and the connection closes at once.
Text input (reminders, clipboard search): T0 keeps IME and TSF off. A field opens a short-lived
thread (`platform/textinput.rs`) with a 1 x 1 px, alpha-1 popup at the caret that takes the
focus and keeps IME/TSF (so composition and the emoji panel work); keys and committed text are
posted to T0, which owns the buffer (`edit::Edit`, pure). Escape, Enter, a click elsewhere or a
collapse closes it; the thread, its window and the system's IME windows for it end together.
`--data-dir <path>` (test aid) moves `pilox.db`, `clip\` and `shelf\`; every script uses a
test folder under `target\` that is emptied after the run.

**6. Fullscreen game strip and smart hiding** (Phase 6)
APIs: `SHQueryUserNotificationState`, `SetWinEventHook(EVENT_SYSTEM_FOREGROUND,
EVENT_OBJECT_LOCATIONCHANGE)`, foreground rect vs `rcMonitor`, `GetCursorInfo`; PDH (`\Processor
Information(_Total)\% Processor Utility`, `\GPU Engine(*)\Utilization Percentage`),
`GlobalMemoryStatusEx`, `IDXGIAdapter3::QueryVideoMemoryInfo`; ETW real-time session on
`Microsoft-Windows-DXGI` / `DxgKrnl` present events for FPS; NVAPI/ADL for GPU temperature.
Flow: foreground event → classify (exclusive, borderless, presentation, none) → GameStrip or
Hidden per setting. Telemetry sampler is a 1 Hz thread that exists only in GameStrip or while the
PC-stats widget is visible. In game mode the proxy is hidden while the cursor is hidden, so aiming
can never hover the island; `Ctrl+Alt+N` or a visible cursor restores it.
Lifecycle: cold sampler and ETW session.
Limits: see section 10 (FPS needs elevation or group membership; CPU temperature has no safe API;
true exclusive fullscreen cannot be overlaid).
As built (Phase 6): the sampler's counters (PDH, NVAPI, interface table) run in a child
`pilox.exe --sampler` that Pilox reads one line a second from and kills when the sampler goes
(PDH kept +3.5 MB in-process after a session); FPS (DXGI Present_Start of the foreground
process) is counted in Pilox by an ETW session that T2 owns while the strip shows. GPU
temperature is read only in the strip. The location and cursor hooks exist only in game mode.

**7. Global mic mute and call timer** (Phase 4)
APIs: `IMMDeviceEnumerator::EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)`,
`IAudioEndpointVolume::SetMute`, `IMMNotificationClient` (device changes),
`IAudioSessionManager2` + `IAudioSessionNotification` + `IAudioSessionEvents` on capture endpoints.
Flow: hotkey toggles mute on every active capture endpoint and shows a HUD. A capture session
entering `AudioSessionStateActive` starts the call timer; all sessions inactive stops it. The
timer label updates at 1 Hz only while visible.
Lifecycle: resident callbacks (event-driven, 0 CPU).
As built: `platform/capture.rs` on T2 (`modules/mic/backend.rs`), capped at 16 endpoints and 64
sessions per endpoint. Session signals post `MicEvent::SessionSignal`; T0 asks T2 for one rescan
at a time (it re-registers `IAudioSessionEvents` on the current sessions and counts the active
ones). The toggle remembers every endpoint's mute before a global mute and the next toggle puts
exactly those states back (endpoints that were muted stay muted). The call timer label is shown
in the Controls Mute tile ("In call mm:ss") and ticks at 1 Hz only while that view is open.

**8. System HUD and quick controls** (Phase 4)
APIs: `IAudioEndpointVolumeCallback` (volume); WMI `WmiMonitorBrightness` events and
`WmiMonitorBrightnessMethods` (internal panel), `SetMonitorBrightness` DDC/CI (external);
`Windows.Devices.Radios.Radio` (Wi-Fi, Bluetooth, airplane via all radios);
`PowerGetEffectiveOverlayScheme` / `PowerSetActiveOverlayScheme` (power mode);
`DEVPKEY_Bluetooth_Battery` through SetupAPI/CfgMgr32 (headphone battery).
Flow: OS callback → `AppEvent::Hud(kind, value)` → Alert state for 1.6 s, coalescing repeats.
Limits: the native volume/brightness flyout cannot be suppressed through a supported API, so
Pilox mirrors it. Night Light has no public API (see section 10).
As built: volume comes from the T2 render-endpoint callback (`platform/endpoint.rs`, shared with
the Music volume row); brightness from `WmiMonitorBrightnessEvent` through an
`IUnsecuredApartment` stub (no process-wide COM security), set with `WmiSetBrightness`, or DDC/CI
when there is no WMI panel (read when Controls opens); radios through `Radio.GetRadiosAsync` +
`StateChanged` (airplane = every radio off); power mode through powrprof's overlay functions
(declared with `raw-dylib`, not generated by the windows crate) and
`PowerRegisterForEffectivePowerModeNotifications`; Bluetooth battery through SetupAPI
`DEVPKEY_Bluetooth_Battery`, read on audio-device changes and when Controls opens; Night Light is
mirrored from the CloudStore blob (byte 18: 0x15 on, 0x13 off; anything else "Not available");
Focus from `SHQueryUserNotificationState` (`QUNS_QUIET_TIME`); system battery from
`GetSystemPowerStatus` on `PBT_APMPOWERSTATUSCHANGE`. Alerts (1.6 s) appear only over the resting
pill; a repeat while one shows updates it and re-arms the timer. Radios, brightness and power
mode are set only from a user click (never by a script).

**9. Creator and streamer tools** (Phase 7)
APIs: obs-websocket v5 (`ws://127.0.0.1:4455`, SHA-256 challenge auth, `RecordStateChanged`,
`StreamStateChanged`) over `tungstenite`; chat through the Web Drawer host (module 13) pointed at
the Twitch/YouTube pop-out chat URL in a movable drawer window.
Flow: when enabled, connect with 30 s back-off; REC state drives a red timer pill.
Limits: export progress of Premiere/After Effects/Media Encoder has no public API. Supported
sources: Media Encoder log tail and a user-chosen output file whose growth is watched; anything
else is out of scope.
As built (Phase 7): `modules/creator`. Off by default (settings.json `creator.enabled`, the
Stream tab's OBS tile). While on and disconnected, T2 reads the TCP listener table for the port
once per 30 s (a T0 one-shot); only when something listens does it connect (loopback) and hand
the socket to the client thread (`pilox-obs`, tungstenite ws://, no TLS), which exists for the
session only. SHA-256 is CNG's `BCryptHash`; a wrong password (close 4009) stops the retries
until the module is switched off and on. Subscribes to Outputs events only and asks
GetRecordStatus / GetStreamStatus after Identified. The pill's label is the clock item; its
one-shot is aligned to the next second of the shown time. Export: settings.json
`creator.export_file` (and optionally `creator.ame_log`), one overlapped ReadDirectoryChangesW on
the file's folder owned by T2 (T2 waits on its queue's wake event and the watch together); the
size is posted at most once a second; 5 s after the last change T2 reads the log's tail and a
file-level result newer than the tracking start ends the watch.

**10. Reminders and overlay alerts** (Phase 5)
APIs: `CreateThreadpoolTimer` for the single next-due reminder; SQLite.
Flow: text entry → small grammar (`in 20m`, `at 5pm`, `tomorrow 9:00 call …`) → row → re-arm the
one timer. Due → Alert state with Snooze (5/15/60 min) and Done, shown over borderless games too.
Lifecycle: one timer handle; no polling.
As built (Phase 5): `modules/reminders` wires `grammar.rs` unchanged; `reminders::submit` adds
the default label. A clock time is computed on the local wall clock (`When::delay_secs`) and
converted to UTC through `TzSpecificLocalTimeToSystemTime`, so a daylight-saving change lands on
the stated local time; durations count from the UTC now. T2 stores rows (cap 200 pending) and
answers every change with the soonest three; T0 arms one `CreateThreadpoolTimer` at the first
one's absolute UTC time (`platform/timer.rs`); the timer object exists only while a reminder is
pending. The Reminders tab (the Widgets tab of Phase 6 will hold the reminder button) has the
phrase field, a hint line and the next three with a Done mark. Due: the Alert shape shows a bell,
the text and 5m / 15m / 1h / Done; unanswered after 30 s it snoozes 5 min.

**11. Desktop-pinnable widgets** (Phase 6)
APIs: extra `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW` windows at the bottom of the z-order,
each with a visual tree on the shared compositor; `GetSystemPowerStatus`; Open-Meteo for weather.
Flow: each widget is a cell in a stackable carousel container; clocks tick on minute boundaries
(seconds only if shown); weather refreshes every 30 min on T2; PC stats share module 6's sampler.
Lifecycle: a widget's surfaces exist only while it is pinned.
Limits: weather is an outbound request, so it is an explicit setting.
As built (Phase 6): no window per widget and no carousel. Clocks and widgets are cells of one
desktop layer window (render/widget_layer.rs), each placed, sized and styled on its own (the
clock's edit mode, menu and debounced save); a widget is a `TextClock` look plus its kind. The
photo frame uses the Warm WARP device of the artwork. With nothing pinned and no clock the
layer window is hidden and its target released. While "show desktop" (Win+D) puts the shell's
desktop in front, the layer is raised just above it: into the topmost band, so only while no app's
window shows over it (`app_over_desktop`). A click on the wallpaper beside a window puts the desktop in
front as well, and the clock stays under that window. The windows go away after the foreground event:
one look more, 0.5 s later. Otherwise the layer (and its hit window)
sit directly above the shell's desktop host (the top-level window owning `SHELLDLL_DefView`,
`Progman` on 24H2+), never HWND_BOTTOM, and a WM_WINDOWPOSCHANGING filter redirects anyone
else's HWND_BOTTOM to that slot (Step 7c-fix).

**12. Notification mirror** (Phase 4)
APIs: `UserNotificationListener.Current`, `RequestAccessAsync`, `NotificationChanged`,
`GetNotificationsAsync(NotificationKinds.Toast)`.
Flow: added toast → title/body/app icon → Alert for 4 s → row in the archive (cap 200).
Limits: the listener requires **package identity**. Pilox registers a sparse package ("package
with external location"), which needs a signed manifest; without it the module reports
"unavailable" and stays off (section 10).
As built: the probe (T2, at the late start) calls `UserNotificationListener.Current`,
`GetAccessStatus`, one `GetNotificationsAsync(Toast)` and the `NotificationChanged`
subscription; on this PC (unpackaged) access reports Allowed and the read works, but the change
event fails with `0x80070490 Element not found`, so the module is "Needs setup" (it never polls).
`packaging\` holds the sparse-package manifest and an owner-only registration script.

**13. Web drawer** (Phase 7)
APIs: `webview2-com`: `CreateCoreWebView2EnvironmentWithOptions`,
`ICoreWebView2Controller::Close`, `ICoreWebView2Environment5::BrowserProcessExited`; drawer window
uses `DWMWA_SYSTEMBACKDROP_TYPE` + `DWMWA_WINDOW_CORNER_PREFERENCE`.
Flow: open → create environment (user data in `%AppData%\Pilox\webview`) → controller in a rounded
drop-down window under the island. Close → `Controller.Close()`, release environment, wait for
`BrowserProcessExited`; if any `msedgewebview2.exe` child survives 3 s, terminate it by PID.
Lifecycle: strictly cold. `WebView2Loader` is loaded on first open, never at startup.
As built (Phase 7): `modules/webdrawer` (pure lifecycle), `platform/webview.rs`, `app/web.rs`.
T2 loads `WebView2Loader.dll` (next to pilox.exe, copied there by build.rs from the
`webview2-com-sys` crate; the import table has no WebView2 entry) by full path and checks for a
runtime; T0 creates the environment only while the island is at rest, then the controller in a
hidden window, navigates, and shows the window once the island rests in the drawer header. The
drawer and the movable chat drawer share one environment. Close: the window is cloaked at once;
Controller.Close() runs when nothing animates; the environment is kept until
BrowserProcessExited (to hear it), then released and the loader freed on T2; 3 s after the
close T2 terminates any `msedgewebview2.exe` below this process (by PID, created after Pilox).
The runtime's own `EmbeddedBrowserWebView.dll`, loaded by the loader, stays mapped after the
first use (measured).

**14. Utilities and global shortcuts** (Phase 2 base, Phase 4 tools)
APIs: `RegisterHotKey` (`MOD_NOREPEAT`), `WM_HOTKEY`. Snip: full-virtual-screen
`WS_EX_NOREDIRECTIONBITMAP` overlay, `BitBlt` capture of the selected rectangle → clipboard + PNG.
Eyedropper: magnifier overlay, `GetPixel` on a screen DC under the cursor → hex to clipboard.
Defaults: `Ctrl+Alt+N` open/close, `P` play/pause, `M` mic mute, `H` hide, `S` snip, `C` eyedropper.
Limits: a hotkey already owned by another app fails to register; the settings menu shows the conflict.
As built (`platform/overlay.rs`, `modules/tools`): GDI rather than composition, because the
overlay shows a frozen copy of the screen: one `BitBlt` from a `CreateDCW("DISPLAY")` DC into a
DIB section, a `CS_OWNDC` topmost popup that paints it (snip: the outside of the selection dimmed
with `AlphaBlend`; eyedropper: an 11 px area magnified 12x with a colour swatch). The window,
class, DCs, bitmaps and brushes are destroyed on completion. T0 has IME and the text services
framework disabled (Pilox has no text input), otherwise the first focusable window creates
"IME"/"MSCTFIME UI" windows that outlive the tool. Snip → clipboard (`CF_DIB`) and
`Pictures\Pilox\Snip <time>.png` (WIC on T2); colour → clipboard `#RRGGBB`. `--sink <dir>`
(scripts only) sends both to files instead.

**15. Pilox's own taskbar** (Phase 8 as a notch; the dock since 2026-12-23, off by default)
`app/taskbar.rs`, `app/dock.rs` (menu, names, auto-hide), `render/taskbar_view.rs`, `modules/taskbar`, `platform/appbar.rs`. Cold: window,
view, icons and lens exist only while it is on.
The Windows taskbar is put on auto-hide and its window hidden (`ShowWindow`), after the owner's state
is written to `taskbar-restore.json`; off, exit and the next start after a kill put both back, and
the panic hook shows it. Explorer shows its bar again when bars or displays change: it is hidden
again on appbar notifications and foreground changes. The dock keeps no part of the work area (since
2026-12-26, the owner: other apps must open in full screen): it is an appbar without a place (`ABM_NEW`
alone), so a maximised window gets the whole monitor, and it steps aside for the window in front when
that reaches into its place (`needs_room`), with the slide of auto-hide; the bottom edge brings it back.
Nothing says that a window was maximised where it is, so one WinEvent hook follows the window in front
(`FrontWatch`: `EVENT_OBJECT_LOCATIONCHANGE`, 120 ms after its last move). `ABN_FULLSCREENAPP` hides the
dock, but not for a maximised window, of which explorer says it too. The widgets leave its strip free
themselves (`dock_strip`).
Apps: the shortcuts in the taskbar's own pin folder (Store apps are pinned without a file: they
appear only while they run) plus `EnumWindows` on shell hook messages; keyed by executable path or
AppUserModelID; icons from the shell in the helper process. Its glass is a lens of its own
(`app/glass.rs`), so the dock's window stays out of screenshots while it shows.
Start is `SC_TASKLIST` to the taskbar's window, search a shell folder, quick settings and
notifications `ms-actioncenter:`; all work while the Windows taskbar is hidden (tried on 26340).
`ms-actioncenter:` only ever opens, and the dock takes no focus that would close a panel, so a second
click closes the panel that shows with `WM_CLOSE` (`toggle_flyout`). Quick settings may show without the
focus: what shows counts, not what is in front.
Hidden icons (`platform/tray_popup.rs`): there is no API to read them, but the taskbar's own arrow is a
button to UI Automation and works while the bar is hidden. T2 presses it and puts Windows' popup over
the dock's arrow (below: how it is found); when no popup comes the whole Windows taskbar is lent.
While Start is open explorer keeps its bar in a higher window band, where nobody else sees its buttons:
Start is closed first, with `SC_TASKLIST` (`reach_buttons`). After a `WM_CLOSE` to Start the bar stayed
up there in three of four tries, and then the same command, twice, brings it down.
A place in the work area would cost more: changing it stops the whole desktop, the mouse too, for 0.45 s
and the first time for 1.5 s, by `ABM_SETPOS` and `SPI_SETWORKAREA` alike (measured with a separate
program on the owner's PC).
Pins: Windows has no API to pin an app, so the dock keeps two lists of its own (`dock_pins`,
`dock_unpinned`) over Windows' pins, which it never changes. Menu: the system's (`platform/tray.rs`),
made dark for the dock through uxtheme's ordinals 135 and 136. "Close" posts `WM_CLOSE`, so an app may
still ask to save. Auto-hide (`dock_autohide`, off by default): the content slides past the edge and
the window's region shrinks to a 2 DIP line, whose first pointer message brings the dock back. Two one-shot timers, no polling; the glass goes 2.5 s after the dock.
Main monitor only (the island's).

*It always comes back* (round 6, `platform/guard.rs`): while the dock is on, a second small process
(`pilox.exe --guard <pid> <folder>`: no window, no COM) waits for Pilox to end. If the restore file is still
there then, it shows the Windows taskbar and puts the owner's state back, so neither a crash in a driver
nor Task Manager leaves the owner without one. When Windows ends the session Pilox restores at once on
T0. A crash after the first minute makes Windows start Pilox again (`RegisterApplicationRestart`, not
after a reboot).

*Explorer restarts* (`TaskbarCreated`, `on_taskbar_created`): tray icon, the dock's place on the edge, the
hidden taskbar, the full-screen watch, the widget layer and its glass are asked for again.

*The hidden icons' arrow* is found by its glyph (U+ED14 or a chevron of the icon font), not by name or
place, so the language and the reading direction of Windows do not matter.

**16. Zero telemetry and diagnostics** (Phase 1 logger, audited every phase)
Everything under `%AppData%\Pilox\`. Logger: two files, `pilox.log` and `pilox.1.log`, 1 MB each
(2 MB cap); lines are buffered in a fixed 256-entry ring and flushed by T2. Network egress exists
only in: LRCLIB (1), Open-Meteo (11), user-pinned sites (13), obs-websocket on localhost (9), the
LAN Deck server (4), and the owner's calendar feed (14, 2026-12-23: one request at start and every
30 minutes, only while an iCal address is set in Settings › Calls; the address is never logged or
exported). Each is off until the user turns it on.

**17. Wallpaper** (2026-12-23, off by default; Settings › Desktop)
`app/wallpaper.rs`, `modules/wallpaper`, `platform/wallpaper.rs`, `platform/videowall.rs`.
A picture goes to Windows (`IDesktopWallpaper`, on T2) and costs nothing afterwards. The owner's own
is kept first in `wallpaper-original.json`, whether it was set for all monitors or for each, with a
copy of the picture; it comes back unless the owner chose another in Windows meanwhile.
A video plays in a child process (`pilox.exe --video`): in Pilox itself the decoder and the GPU
driver kept 60 MB after the first video. It owns one layered child window per monitor inside
`Progman`, under `SHELLDLL_DefView` (24H2 and later; the second `WorkerW` before), and an
`IMFMediaEngine` per window: GPU decoding, muted, looped, cropped to fill. It pauses while a window
covers the monitor (looked for once a second while playing, on window events while paused) and
while Pilox says so: on battery, locked, display off. Pilox talks to it over its pipes; when they
close it ends. Active budget: about 135 MB for one 1080p video.

---

## 10. Platform limits that shape the design

These are properties of Windows, not open design questions. Each has a defined behaviour.

| Area | Limit | Behaviour |
|---|---|---|
| True exclusive fullscreen | A topmost window cannot draw over it | Strip works for borderless and flip-model "fullscreen optimized" games (the Windows 11 default); otherwise Pilox hides |
| FPS via ETW | Real-time ETW sessions need elevation or membership of *Performance Log Users* | FPS shows when permitted; otherwise the strip omits it and settings explain why |
| CPU temperature | No unprivileged API; ring-0 drivers (WinRing0) are blocklisted as vulnerable | Not shown. GPU temperature via NVAPI/ADL when the vendor DLL is present |
| Notification listener | Needs package identity | Sparse package registration in Phase 4; module off when unregistered |
| Night Light | No public API (undocumented CloudStore registry blob) | Read-only state mirror at most; no toggle |
| Native volume/brightness flyout | Cannot be suppressed with supported APIs | Mirror in the island |
| System tray icons | No enumeration API | The dock opens Windows' own popup with them |
| Render/export progress | Other apps' taskbar progress is not readable | Media Encoder log + watched output file only |
| Z-order | Start, Task View and the lock screen sit in higher window bands (needs UIAccess + signing) | Pilox is ordinary topmost |
| Liquid Glass refraction | No displacement or custom shader in composition effects | Own capture + shader (§8.1), at the price of leaving the island out of captures |
| Host backdrop on a topmost no-activate tool window | Must be proven on the target build | First task of Phase 2 is a spike; fallback is the solid-tint path |

## 11. Setup (round 6)

`platform/setup.rs`, no installer program and no administrator rights. `PiloxSetup.exe` is pilox.exe with
`WebView2Loader.dll` and the licence notices packed in as resources (`scripts/packing.ps1`); started from
anywhere but its installed place it asks, closes a running Pilox as its own Quit does, copies itself to
`%LocalAppData%\Programs\Pilox` and adds a Start menu entry and an entry in Windows' list of apps.
`--uninstall` (what Settings › Apps starts) takes that back, with the Run value and the hooks in Claude
Code's and Codex's settings; it asks before it deletes the owner's settings and never deletes a file
that is not Pilox's. A copy in the temporary folder finishes the removal, because a running exe cannot
delete itself; that copy stays there for Windows to clean up. `--quiet` asks nothing and keeps the
settings. A test instance uses names of its own. `scripts/package.ps1` makes it all and signs when it is
given a certificate; gate: `scripts/setup.ps1`.

### 11.1 The Microsoft Store version

A way to give Pilox out without buying a certificate: the Store signs MSIX packages itself.
`scripts/store.ps1` writes `target\store\Pilox_<version>_x64.msix` with Windows' own packaging component
(`IAppxFactory` in AppxPackaging.dll, no SDK), which also checks the manifest
(`packaging/store/AppxManifest.xml`; Windows 11 only). The same pilox.exe runs in it and finds out by itself
(`platform/package.rs`: it has a package identity and lies in that package's folder):
* Data: `LocalState\Pilox` of the package, not `%AppData%`, whose packaged copy no other program sees. The first
  start copies an older download's files over.
* "Start with Windows": the package's startup task (`StartupTask`, on T2); a private Run key would start nothing.
* The agents' hooks call the alias `%LocalAppData%\Microsoft\WindowsApps\pilox.exe`: the package's folder changes
  with every version. The alias runs as a console program, so that the hook's answer comes back.
* Night Light opens Windows' page (its registry blob would be written into the private copy). No UAC prompt
  anywhere: the package declares the remote's firewall rule (TCP 47820, private networks).
* The clipboard history is off until the user switches it on (Store rule 10.5.5); the download keeps it on.
* The Notifications tab shows: the package has the identity Windows asks for.
Not run as a package yet: that needs developer mode or the Store itself.

# Pilox — rules for the code

What every change keeps to. The design is in `ARCHITECTURE.md`, the look in `UI_SPEC.md`. Comments in the code
name these sections by number.

## 1. Budgets (a change that breaks one is not done)

| Budget | Limit | How it is measured |
|---|---|---|
| Idle working set | before the start-up trim: fail > 60 MB. At rest (after the trim): ≤ 45 MB | `scripts/measure.ps1`: one sample 3 s after start, one after 10 s idle |
| Idle private bytes | fail > 25 MB (the trim cannot hide this one) | `scripts/measure.ps1` after 10 s idle |
| Active working set | ≤ ~120–150 MB while a heavy feature runs | `scripts/measure.ps1 -Scenario <name>` with the feature running |
| Idle CPU | 0 ms of process CPU time over 10 s | `TotalProcessorTime` delta in `measure.ps1` |
| Animation | one tick per monitor refresh, no missed frames in the demo run | frame stats logged when an animation settles |
| Leak check | between the 70 s and 125 s samples of a 130 s demo loop: working set growth < 1 MB, handle growth ≤ 2, GDI and USER counts unchanged | `scripts/measure.ps1 -Soak` |

**Pay for what you use.** A feature that is off costs nothing at run time, and turning it on and off again leaves
threads, handles and private bytes flat. While a heavy one runs (mirroring, recording, rich animation) smoothness
and quality come first: never lower the frame rate or the resolution to save memory. Stopping it cancels its
timers, captures and threads at once.

## 2. Stack

* Rust stable, pinned in `rust-toolchain.toml`, host `x86_64-pc-windows-gnu`. Before the first build run
  `scripts/dlltool.ps1` once. Linking goes through the toolchain's own `rust-lld` (`.cargo/config.toml`); GNU ld
  mislinks the import libraries and the program crashes at load, so that setting stays.
* The `windows` crate for every Win32, COM and WinRT call, with only the features in use.
* Drawing: Windows.UI.Composition visuals in a Win32 window; Direct2D and DirectWrite only for text and icon
  surfaces. DWM is the render thread.
* Not used: Electron, WebView2 outside the web drawer, any async runtime, wgpu, skia, winit, egui, a crate that
  compiles C or C++, telemetry or crash-upload code. A new dependency needs a reason and a licence that fits
  GPL-3.0.

## 3. Threads

* **T0 (UI, STA)** owns both windows, the compositor, every visual and all app state. It blocks only in
  `GetMessageW`: no file, network, SQLite, `Sleep`, mutex, or `.get()` on a WinRT operation.
* **T1 (frame clock)**: only `DCompositionWaitForCompositorClock` and `PostMessageW(WM_APP_TICK)`; parked while
  nothing animates.
* **T2 (worker, MTA)**: all blocking work. Results come back through `post_event(AppEvent)`.
* WinRT and COM callbacks arrive on any thread. They build an `AppEvent`, post it and return.
* No polling loops and no repeating timers at idle. Something periodic exists only while what it feeds is
  visible, at 1 s or slower.

## 4. The tick path (`WM_APP_TICK`) does not allocate

Inside the tick and everything it calls: no `Box`, `Vec` growth, `String`, `format!`, logging, locks, file or COM
object creation. Only: read the clock, step springs, write properties on visuals that exist, update the hit region.
A theme change swaps brushes; it does not rebuild the tree.

## 5. Memory

* The Resident, Warm and Cold tiers are in ARCHITECTURE §4. A Cold module is created on the user's action and
  fully released when it closes.
* Every collection fed by the system has a hard cap written next to its declaration.
* Images are decoded directly to their display size.
* `AppEvent::Trim` is handled in every module that holds panel-only data.

## 6. Code

* `panic = "abort"`, with a panic hook that writes to `pilox.log`.
* Every `unsafe` block has a `// SAFETY:` line. `unsafe` stays inside the `platform/` and `render/` wrappers.
* Owned handles live in RAII types with `Drop`.
* No `unwrap()` or `expect()` on a system result outside tests: use `?` and log the `HRESULT`.
* Geometry is `f32` DIPs until the final conversion to pixels.
* Window procedures never panic and never re-enter app state. Many Win32 calls send messages to our own windows
  synchronously, so a message that arrives while a handler runs is left to `DefWindowProcW` or posted again.
* Input is translated by a pure, tested function into an intent that `--demo` can fire too.
* One module is one folder under `src/modules/`. Modules talk through `AppEvent`, not to each other.
* Comments say why, not what.

## 7. Privacy

Everything stays in `%AppData%\Pilox\`. No telemetry, no update check, no crash upload. The only places that use
the network are listed in ARCHITECTURE §9.16, each off until the user turns it on. Never log clipboard contents,
notification text, file paths from the shelf, song titles or lyrics queries.

## 8. Before a change is done

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`; for a change to the program itself
also `scripts/verify.ps1`, which builds it, runs it and measures it on the screen (leave the mouse alone meanwhile).

## 9. Never

* A global mouse or keyboard hook or a raw-input sink. Hit-testing uses the proxy window's region
  (ARCHITECTURE §5.1).
* Moving the user's pointer or sending keys to check something. `--demo` and the scripts do it without.
* A gate made weaker, or a measurement skipped, to get a change through.

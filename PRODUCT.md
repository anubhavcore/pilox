# Product

<!-- impeccable:product-schema 1 -->

Drawn from the repository's own documents (packaging/store/LISTING.md, docs/ARCHITECTURE.md, docs/RULES.md) and the
owner's decisions. Lines marked *inferred* were not confirmed by the owner in words.

## Platform

adaptive

Native Windows 11 (Rust, Win32, Windows.UI.Composition). The one web surface is the phone's page
(`assets/remote/`), opened in the phone's own browser.

## Users

Anyone with a Windows 11 PC: Pilox is free and open source, for any PC. They glance at it while they do something else:
what is playing, a meeting that starts, a reminder, the headphones' battery (*inferred* from the Store text).
Developers are a second group: they watch Claude Code and Codex and answer their requests from the island.

## Product Purpose

A small island at the top of the screen that stays out of the way until something happens, then shows it; a click
opens a panel with the things used all day. Around it: desktop widgets, a dock, wallpapers, a phone remote and the
pet Mochi. Success is that it looks and moves better than anything like it while the PC does not notice it.

## Positioning

Light by design: a native program that does no work while nothing changes (0 ms of CPU at idle). Private by design:
no account, no ads, no tracking, and everything that uses the internet is off until it is switched on.

## Operating Context

Always on screen, over other people's windows and wallpapers, at any display scale; hidden or slim during games and
full-screen films. Text is read in glances of a second. Controlled by pointer, hotkeys and the phone.

## Capabilities and Constraints

- Every feature and view: docs/UI_SPEC.md. Budgets for memory, CPU and motion: docs/RULES.md section 1.
- No browser technology outside the web drawer; drawing is vector shapes composited by Windows.
- A font or picture that ships inside Pilox needs a licence that fits GPL-3.0 (NOTICE.md).
- Text must survive other languages: a character the font lacks falls back to a Windows font.
- Free, under GPL-3.0. No paid parts, no trial, no licence keys.

## Brand Commitments

- Name: Pilox. Pet: Mochi, a cream cat (`scripts/mochi_rig.py`).
- Refine, do not replace (owner, 2026-12-26): the glass island, the dot-matrix widgets and Mochi stay.
- The interface's font is Bahnschrift; big numbers are dots (owner, 2026-12-26).
- Wording is plain and short, in British spelling ("colour").

## Evidence on Hand

- Measurements: `scripts/verify.ps1` prints them. Store pictures: `scripts/store_shots.ps1`.
- No reviews, customer counts, awards or press exist. Do not invent any.

## Product Principles

1. Nothing moves, sounds or uses the network without a reason the user can see.
2. A glance is enough: the one thing that matters first, details on a click.
3. Look and smoothness come first while a feature runs; at rest it costs nothing.
4. Never show a cut text that looks whole, or a number that is not true.

## Accessibility & Inclusion

Text contrast at least 4.5:1, secondary text 3:1, on every theme over a white and a black backdrop (tested in
`render/theme.rs`). Pointer targets at least 28 x 28 DIP. Names through UI Automation. Windows' high contrast and
"animation effects" settings are respected.

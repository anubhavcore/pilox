---
name: Pilox
description: A glass island, dot-matrix widgets and a small cat, on any wallpaper
colors:
  obsidian: "#0E0E10"
  obsidian-border: "#222226"
  white: "#FFFFFF"
  blush: "#F9CBE1"
  matcha-lime: "#C4E59F"
  lime-fill: "#181C14"
  lime-border: "#38442C"
  pastel-rose: "#F6A9C9"
  rose-fill: "#1C1518"
  rose-border: "#44323A"
  warm-gray: "#8A8A90"
  warm-gray-on-light: "#5A5A60"
  dot-dim: "#2A2A2E"
  phone-canvas: "#0E1014"
  phone-canvas-light: "#F5F6F2"
  phone-text: "#F0F0F7"
  phone-text-light: "#181A1F"
  phone-card: "#181B21"
  phone-card-light: "#FFFFFF"
  phone-container: "#22252D"
  phone-container-light: "#EEEEEC"
  phone-muted: "#A2A5B0"
  phone-muted-light: "#5A5D66"
  phone-lime: "#B8D46A"
  phone-on-lime: "#161F00"
  phone-lime-container: "#283500"
  phone-on-lime-container: "#D1EE81"
  phone-lime-ink-light: "#5E7A12"
  phone-sand: "#DFC191"
  phone-live: "#21C45D"
  phone-error: "#FF5449"
typography:
  display-xl:
    fontFamily: "Pilox Dot"
    fontSize: "48px"
    letterSpacing: "-1px"
  display-lg:
    fontFamily: "Pilox Dot"
    fontSize: "40px"
    letterSpacing: "-0.5px"
  display-md:
    fontFamily: "Pilox Dot"
    fontSize: "28px"
  page-title:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "28px"
    fontWeight: 600
    lineHeight: 1.33
  headline-md:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "18px"
    fontWeight: 600
    lineHeight: 1.33
    letterSpacing: "-0.2px"
  number:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "17px"
    fontWeight: 500
    lineHeight: 1.33
    fontFeature: "tnum"
  title-sm:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "15px"
    fontWeight: 600
    lineHeight: 1.33
  body-sm:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.33
  label-md:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "12px"
    fontWeight: 500
    letterSpacing: "0.4px"
  label-sm:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "11px"
    fontWeight: 600
    letterSpacing: "0.8px"
  label-xs:
    fontFamily: "Bahnschrift, Segoe UI Variable Text"
    fontSize: "10px"
    fontWeight: 500
    letterSpacing: "0.6px"
rounded:
  tile: "14px"
  card: "26px"
  island: "28px"
spacing:
  gutter-sm: "8px"
  card-gap: "12px"
  card-pad: "16px"
components:
  button-small:
    height: "24px"
  button-medium:
    height: "28px"
  button-large:
    height: "34px"
  widget-card:
    backgroundColor: "{colors.obsidian}"
    textColor: "{colors.white}"
    rounded: "{rounded.card}"
    padding: "16px"
  pill-primary:
    backgroundColor: "{colors.lime-fill}"
    textColor: "{colors.matcha-lime}"
    typography: "{typography.label-sm}"
  pill-alert:
    backgroundColor: "{colors.rose-fill}"
    textColor: "{colors.pastel-rose}"
    typography: "{typography.label-sm}"
---

# Design System: Pilox

A record of what is built (round 7, 2026-12-26). Views and their layouts: docs/UI_SPEC.md. Values live in code:
`src/render/matte.rs` (widgets), `src/render/text.rs` (type), `src/render/theme.rs` (the island's themes). Sizes
are DIP, written here as px.

## Overview

**Creative North Star: "An instrument set into the glass"** (*inferred*, not the owner's words)

Two materials. The island, Settings and the dock are real glass: the desktop itself, bent at the edges. The widgets
are matte cards with numbers made of dots, like a small display on a desk. Mochi is the one soft, drawn thing.

**Key Characteristics:**
- One sans for all text; dots only for big numbers.
- Matte cards are flat: a fill, a 1 px inner border, nothing else.
- Lime means live or "do this"; rose means attention. Everything else is ink, white or grey.

## Colors

Near-black, white and blush cards with two pastel signals.

### Primary
- **Matcha Lime** (#C4E59F): the primary action, live dots, today.

### Secondary
- **Pastel Rose** (#F6A9C9): alerts, charts, a stop or pause.

### Neutral
- **Obsidian** (#0E0E10): the default card, and the ink on White and Blush.
- **White** (#FFFFFF) and **Blush** (#F9CBE1): the light cards.
- **Warm Gray** (#8A8A90, #5A5A60 on light cards): small labels. On glass: white at 77 %.

The island takes one accent per theme, and the album's colour while music shows (docs/UI_SPEC.md section 3).

## Typography

**Interface font:** Bahnschrift, which comes with Windows; Segoe UI Variable Text if it was removed.
**Display font:** Pilox Dot, drawn in code (`modules/widgets/dotmatrix.rs`).
**Clocks:** the desktop clocks keep their own faces, chosen by the user (`textclock.rs`).
**The phone's page:** the phone's system font. Bahnschrift is Microsoft's and may not be sent to a phone.

### Hierarchy
- **Display** (dots, 48 / 40 / 28): a clock, a countdown, a temperature, a charge level.
- **Page title** (600, 28): the name of a Settings page.
- **Headline** (600, 18) and **title** (600, 15): a card's title, a song.
- **Number** (500, 17, equal-width digits): a time in a row, the time left, the timer's neighbours.
- **Body** (400, 13) and **secondary** (400, 12): text in the island and Settings; 14 for a Settings row.
- **Label** (600, 11, spaced, capitals): a widget's small labels and pills.

### Named Rules
**The 28 Rule.** Dots start at 28. Below that they are too thin to read, so a number is set in the sans.
**The Line Box Rule.** Text has a line box of 1.33 and its baseline at 1.079, whatever the font says; it is set once
in `text.rs`, never corrected view by view.

**The Header Rule.** A small card without a badge has a label; a card with a badge, and a wide one, has a title.

## Layout

Widgets sit on a grid of 158 px units with 12 px between them and 16 px inside. The island's card is 420 wide with
12 px padding; its views start 38 px from the top.

## Elevation & Depth

Matte cards have no shadow. Depth belongs to the glass (island, dock, Settings, Clear widgets), whose blur, bend and
edge are described in docs/ARCHITECTURE.md section 8.1.

## The phone's page

`assets/remote/`, read in the hand and pressed by a thumb: its own dark and light set (`phone-*` above), the phone's
system font, cards of radius 24, tiles of 16, capsules for buttons. Lime is the one thing to press or the thing that is
on; sand is brightness; crimson is shut down, muted and armed.

**The Thumb Rule.** What is pressed is 44 px high, or has a border nobody sees that makes it so. No text under 12 px,
no field under 16 px.

## Shapes

Capsules for pills and the resting island, a continuous-curvature corner on the open card, radius 26 on widgets, 14 on
tiles. Icons are one stroked line set, 1.6 px, round ends, no fill.

## Components

### Buttons
Three heights: 24 in a row, 28 for chips and steppers, 34 for a view's main action. Hover and press are one highlight
that fades in 120 ms; a press shrinks by 1 px.

### Cards
Surfaces: Dark, White, Blush, Clear (real glass). A click opens the card's sheet, which grows out of the card.

### LED bar
A row of dots, lit over dim: charge, seconds, volume, a session's progress.

## Do's and Don'ts

### Do:
- **Do** use `UI_FAMILY` for interface text and `matte::NUMBER` for a number under 28 px.
- **Do** ask for equal-width digits wherever a number ticks.
- **Do** check a new view on a white, a dark and a colourful wallpaper.

### Don't:
- **Don't** set small numbers in dots.
- **Don't** put a label over a page title, or a button where the few choices can all be shown.
- **Don't** use two names for one thing: the phone's page is "Remote", a widget has one name everywhere.
- **Don't** add blur, gradients or shadows to a matte card.
- **Don't** use lime or rose as decoration.
- **Don't** bundle a font without a licence that fits GPL-3.0 (`NOTICE.md` lists them).

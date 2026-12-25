---
version: alpha
name: Rusty HWInfo
colors:
  surface: "#121820"
  on-surface: "#e4edf6"
  primary: "#5fd7d7"
  on-primary: "#121820"
  secondary: "#afafff"
  muted: "#a8a8a8"
  warning: "#ffd787"
  ring: "#ffffff"
typography:
  body:
    fontFamily: monospace
    fontSize: 1rem
    lineHeight: 1
  heading:
    fontFamily: monospace
    fontSize: 1rem
    fontWeight: 700
rounded:
  square: 0px
spacing:
  cell: 1em
  gutter: 2em
components:
  table: { backgroundColor: "{colors.surface}", textColor: "{colors.on-surface}" }
  tab-active: { backgroundColor: "{colors.primary}", textColor: "{colors.on-primary}" }
  group: { backgroundColor: "{colors.surface}", textColor: "{colors.secondary}" }
  detail: { backgroundColor: "{colors.surface}", textColor: "{colors.muted}" }
  missing: { backgroundColor: "{colors.surface}", textColor: "{colors.warning}" }
  cursor: { backgroundColor: "{colors.surface}", textColor: "{colors.ring}" }
---

## Overview

Dense operational. Linux users comparing rails and temperatures need a steady, legible, specific table, not a dashboard of individual meters.

## Signature Element

A fixed inspector beneath the readings explains the selected sensor. Keep counter averages, voltage requests, raw inputs and estimates distinguishable even when there is no room for a source column.

## Colors

Target dark terminals with AA contrast. Keep the user's foreground and background for ordinary rows. Use xterm indices 80 for current and active, 147 for groups, 248 for secondary text, 222 for cautions and 15 for focus. Reserve bright ink for readings and navigation. NO_COLOR retains the text markers and emphasis; use it with light themes.

## Typography

One terminal cell grid, regular and bold. Respect terminal font and fallback (e.g. Noto Sans Mono CJK). Size strings by display width, breaking only between graphemes.

## Layout

One-cell edge and two-cell indentation. Pin view names, column labels, selection detail and keys. Only the table scrolls. At 120×40 include source hints; at 80×24 keep four numeric columns aligned. Narrower terminals can omit history columns before sacrificing Current. Below 40×9 show a resize message. Compact mode keeps the table and trims secondary chrome.

## Elevation & Depth

Flat. No shadows, cards or ornamental borders.

## Shapes

Square cell edges throughout.

## Components

Numbered tabs use a visible active marker: Electrical, Temperature, All sensors, Memory, CPU and Graphics. Keep all six keys visible even at minimum width. CPU and Graphics include whole device groups, not just their temperatures. Pair matched CPU clocks and temperatures in both CPU and All sensors.

Device headings use disclosure signs, readings have units, and a persistent pointer marks the focused line. A dash is missing, never zero. Distinguish waiting, no data, unreadable inventory and stale results. Memory scrolls from live DRAM sensors into the controller, firmware and stored SPD snapshot. Group matching channels, wrap timing names with their cycle counts, and label warnings as actual/minimum even without color.

## Motion & Interaction

Instant keyboard changes, no animation or hover dependence. Redraw on resize and data changes. Keep navigation responsive while sampling. A view change must not reset statistics.

## Do's and Don'ts

Right-align numbers; keep limits separate from measured draw. Never add overlapping domains or invent an unidentified rail. Do not hide a lone unpaired core clock.

## Accessibility Constraints & Accepted Debt

Provide a plain snapshot for pipes and screen readers. Pair color with labels. Terminal palettes and emoji widths vary; test wide characters and monochrome. No pointer required.

## Research Log

The Omarchy Hardware Sensors table supplies view order, grouping and attribution rules. The Slate Console palette informed the dark color roles. The terminal owns type and size, unlike a web dashboard.

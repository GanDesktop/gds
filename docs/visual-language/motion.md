# Motion

Motion in GDS clarifies spatial transitions without competing with content. Components reuse `gds::appearance::motion`'s target-value transitions (`use_transition`) and `--gds-motion-*` CSS tokens rather than stacking extra entrance wrappers.

## Reduced-Motion Policy

Files, Images, and Agents each expose an independent **Interface animations** preference (`animations_enabled`, default `true`), combined in `src/appearance` with the desktop's reduced-motion setting:

```text
effective_reduced_motion = !animations_enabled || system_reduced_motion
```

- **Platform discovery**: On Linux, GDS subscribes to XDG Settings Portal reduced-motion reads and change signals on the application's Tokio runtime (no polling or per-frame D-Bus queries), and synchronizes `--gds-motion-*` and `--zui-motion-duration-*` tokens across active windows.
- **Immediate settlement**: When `effective_reduced_motion` is true, in-flight transitions snap immediately to their target and decorative spinner loops stop requesting frames. Functional timers—notification auto-dismiss, file transfers, network heartbeats, terminal output, and media playback—continue unaffected.

## Standard Transitions

All animated transitions use **`ease-out cubic`** (`cubic-bezier(0, 0, 0.2, 1)`) without spring overshoot, pre-step `8 ms` from rest so the first rendered frame advances immediately without stall, retarget smoothly from the currently displayed value when reversed mid-flight, and stop scheduling frames once settled:

| Surface / Control | Duration | Behavior |
| --- | --- | --- |
| **Menu & dual-icon hover (`--gds-motion-fast`)** | `100 ms` | Crossfades `ApplicationMenuButton` (`24 px` brand mark → `16 px` `Menu` on pointer `:hover` only) and `IconButton` hover glyphs. |
| **`ToggleSwitch` (`--gds-motion-inline`)** | `140 ms` | Interpolates circular thumb `translateX` (`20 px` `Md` / `16 px` `Sm`) and `color-mix` track/border/thumb colors simultaneously. |
| **Inline text-button keytips** | `140 ms` | Smoothly expands/contracts button width for measured modifier hint (`Ctrl` / `Alt`); reserves zero extra width at rest. |
| **Section chevrons (`DisclosureIcon`)** | `140 ms` | Rotates a right-facing chevron 90° on expand inside fixed-size icon/label slots (`DisclosureIcon(expanded = ...)`). |
| **Sidebar width (`use_sidebar_presentation`)** | `160 ms` | Sampled once by the workspace host and shared across the entire left column (see [Sidebar Anatomy](sidebar.md)). |
| **Files panels & footer controls** | `160 ms` | Details panel width (`0 ↔ 280 px`), terminal dock height (including maximize/restore), sidebar group curtains, footer `Ctrl+F` search input, and compact/expanded footer status pills. |
| **Loading indicator (`gds::ui::Spinner`)** | `1450 ms` sweep / `2200 ms` orbit | Analytical SDF round-capped arc breathing smoothly (`54° ↔ 280°`, `cubic-bezier(0.4, 0, 0.2, 1)` with 270° per-cycle advance) over a `14%` concentric track; freezes to a static `260°` arc with zero frame scheduling under reduced motion. |
| **Indeterminate capacity bar (`CapacityBar`)** | `1650 ms` dual-wave | Analytical SDF dual round-capped waves (`cubic-bezier(0.4, 0, 0.2, 1)`) gliding inside the `4 px` track; freezes to a centered `36%` muted pill with zero frame scheduling under reduced motion. |
| **Toast notifications (`NotificationHost`)** | `160 ms` in / `140 ms` out | Enters downward from `-8 px` (`scale 0.985 → 1`, `opacity 0 → 1`, `ease-out cubic`) and exits rightward `+14 px` (`scale 1 → 0.985`, `opacity 1 → 0`, `ease-in`); logical queue, focus, and occlusion release immediately while the leaving card unmounts on `animationend` (instant under reduced motion). |
| **Files selection & grid reflow** | `160 ms` | Tab, row, and grid-tile highlight crossfades; visible grid tiles interpolate bounds by stable file path; switched tabs fade in from `88%` opacity (initial window render is immediate). |

## Never Animated

GDS never animates streaming agent text, virtualized table row heights, terminal character cells, text-input carets, or translucent surface alpha, and never cross-fades duplicate widget trees.

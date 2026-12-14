# Performance baseline — stage 1

Measured 2026-12-07 on an Apple Silicon Mac (macOS 26), release build,
one window, one shell, JetBrains Mono NL 13 pt, Retina (scale 2).

| Measure | Result | Spec target | Verdict |
|---|---|---|---|
| Launch → first frame | 2.2 s (see below) | < 200 ms | Missed under test conditions, see note |
| `cat` of a 100 MB text file | 2.0 s (≈ 50 MB/s) | — | Baseline |
| Idle CPU, 60 s, nothing changing | 0.07 s of CPU in 60 s (≈ 0.1 %) | ≈ 0 % | Met |
| Memory (RSS), idle | 43 MB | 150 MB at 4 tabs | On track |
| Memory (RSS) after 100 MB `cat` + `seq 10000` | 44 MB | — | Scrollback capped at 10,000 lines |

## Launch time

Timestamps logged with `RUST_LOG=ridge=debug`:

| Point | ms after launch |
|---|---|
| event loop built | 296 |
| `resumed` (macOS hands the app control) | 1471 |
| window created | 2022 |
| fonts ready (loaded on a thread since `main`) | 2022 |
| renderer ready | 2060 |
| first frame presented | 2213 |

Fonts used to be loaded after the window existed (350–550 ms on the
critical path). They now load on a background thread from the top of
`main` and are ready before the window is, so they cost nothing.

What remains is almost all macOS work before and during window creation:
`resumed` alone takes 1.2 s. These runs were started from a background
agent shell, where a bare winit window (no Ridge code at all) took 5–15 s
to appear, so the test conditions inflate it heavily. Ridge's own work
after the window exists is about 190 ms.

**Next:** measure a launch started by a person from the Dock or Finder
(stage 5 adds an app bundle). If that is still well over 200 ms, the
candidates are creating the window before building the event loop's other
state and showing a background-coloured window immediately.

## vtebench

`alacritty/vtebench` at ead8003, `--max-secs 5`, run inside Ridge. Median
time per sample (lower is better):

| Benchmark | Median |
|---|---|
| dense_cells | 9 ms |
| medium_cells | 10 ms |
| scrolling | 22 ms |
| scrolling_bottom_region | 23 ms |
| scrolling_bottom_small_region | 25 ms |
| scrolling_fullscreen | 47 ms |
| scrolling_top_region | 56 ms |
| scrolling_top_small_region | 26 ms |
| sync_medium_cells | 22 ms |
| unicode | 25 ms |

Ridge parses with `alacritty_terminal`, so parsing cost matches
Alacritty's; these numbers are the baseline later stages must not regress.

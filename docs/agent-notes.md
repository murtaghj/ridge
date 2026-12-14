# Coding agents in Ridge — stage 1 notes

How the agents talk to the terminal, captured by running each in a
pseudo-terminal that identifies as Ridge (`TERM=xterm-256color`,
`TERM_PROGRAM=Ridge`) and answers the kitty keyboard query with "supported,
no flags set". Captured 2026-12-07.

| | Claude Code | Codex | opencode |
|---|---|---|---|
| Asks about kitty keyboard (`CSI ? u`) | yes | yes | not installed |
| Turns kitty keyboard on (`CSI > N u`) | **no** | yes (flags 7) | — |
| modifyOtherKeys | no | sets `CSI > 4 ; 0 m` (off) | — |
| Bracketed paste | yes | yes | — |
| Focus reports | yes | yes | — |
| Synchronized output (`?2026`) | no | yes, every frame | — |
| Alternate screen | yes | yes | — |
| Mouse reporting | yes | yes | — |
| Title (OSC 0) | yes, shows state | yes, many updates | — |
| Hyperlinks (OSC 8) | yes | no | — |
| BEL / OSC 9 / 99 / 777 when done | none by default | none by default | — |

## What this means

- **Shift+Enter.** Codex turns the kitty protocol on, so it gets a real
  Shift+Enter (`CSI 13 ; 2 u`). Claude Code doesn't, so it gets the legacy
  fallback `ESC CR`, which it treats as "insert newline". Both should work;
  confirm by hand (checklist below).
- **Stage 4 status detection.** Neither agent rings a bell or sends a
  notification code by default. Both put their state in the window title:
  Claude Code shows `✳ Claude Code` when idle and a spinning character
  (`◐`…) while working, and renames the title to the task (`✳ Ok`). Codex
  updates the title continuously while working. Stage 4 should read
  title changes as its main signal and treat BEL/OSC 9/99/777 as extras.
  Turning notifications on is a per-agent setting (Claude Code:
  `preferredNotifChannel`; Codex: `tui.notifications`), not yet verified here.

## Hands-on checklist (owner)

Not yet done by hand: keyboard and mouse input couldn't be driven from the
build session. Run `cargo run --release` and check:

1. Typing, `vim` (insert, Esc, `:q`), `htop` (mouse clicks), Ctrl+C in a
   running `sleep 100`, Option+B / Option+F word jumps in zsh, accented
   letters (Option+E then E → é).
2. Drag-select text, Cmd+C, Cmd+V. Double-click selects a word,
   triple-click a line. Paste a 5 MB file into `cat > /dev/null`.
3. Scroll back through `seq 20000` with the trackpad; typing jumps back to
   the bottom. Mouse wheel scrolls in `less`.
4. Cmd+= / Cmd+- / Cmd+0 change the font size.
5. In Claude Code and Codex: stream a long answer (no flicker), Shift+Enter
   inserts a newline, paste a multi-line block, resize mid-stream, Esc and
   Ctrl+C behave.
6. Right Option composes: on a UK layout, right Option+3 types `#`, and left
   Option+B still jumps a word back. If you use a non-Latin layout, check that
   Ctrl+C still interrupts.
7. Launch time from your own terminal:
   `RUST_LOG=ridge=debug ./target/release/ridge` and note the
   "first frame" line.

## Hands-on checklist: tabs and windows (stage 2, step 7)

- [ ] Cmd+T three times gives 4 tabs, each titled `zsh — <folder>`.
- [ ] `cd /tmp` in one tab retitles it `zsh — tmp` within a moment; Cmd+T from there opens in `/tmp`.
- [ ] Run `vim` and the tab says `vim — tmp`; quit and it goes back to `zsh — tmp`.
- [ ] Cmd+1…8 select that tab, Cmd+9 the last; Ctrl+Tab / Ctrl+Shift+Tab cycle.
- [ ] Clicking a tab selects it; the × and middle-click close it; `+` opens a tab.
- [ ] Cmd+W closes the active tab; `exit` in a background tab closes only that tab.
- [ ] Cmd+N opens a second window in the same folder; closing every tab in every window quits.
- [ ] Resize the window, switch tabs: background tabs are the right size (`tput cols`).
- [ ] Idle CPU with 4 tabs ≈ 0 % (`ps -o time= -p $(pgrep -x ridge)` twice, 30 s apart).

## Hands-on checklist: title bar (stage 2, step 8)

- [ ] macOS: the traffic lights sit centred left of the first tab, and stay there after a resize, after full screen and back, and after switching apps.
- [ ] Dragging empty strip space (right of `+`) moves the window.
- [ ] Double-clicking empty strip space zooms (or follows System Settings → Desktop & Dock → "Double-click a window's title bar").
- [ ] Linux (niri, GNOME): no system title bar; the minimise / maximise / close buttons work; window edges show resize arrows and resize.

## Hands-on checklist: close confirmation (stage 2, step 9)

- [ ] In a tab running `sleep 100`, Cmd+W shows "Close this tab? sleep is still running." Esc keeps the tab; Cmd+W then Enter closes it.
- [ ] Middle-click and the × on that tab show the card too; clicking outside the card cancels.
- [ ] While the card is open, typing reaches nothing (check the shell after cancelling).
- [ ] Closing the window (red button) with `claude` in one tab asks "Close this window?".
- [ ] Cmd+Q, and Quit from the Dock, with `claude` running in any window: the front window asks "Quit Ridge?" naming every running program. Cancel keeps everything; Quit quits. With only shells open, Cmd+Q quits at once.
- [ ] During a tear-off (tab following the pointer): typing reaches no shell, and Escape puts the tab back. Cmd+T and Cmd+W do nothing until release.
- [ ] `exit` in a tab never asks; a tab at a bare prompt closes without asking.

## Hands-on checklist: dragging tabs (stage 2, step 10)

- [ ] With 4 tabs, drag one sideways: the others open a gap live; release drops it there. A short click (< 4 px) just selects.
- [ ] Drag a tab down out of the strip: a new window appears under the pointer and follows it; release leaves it there. An agent running in that tab keeps running with its output intact.
- [ ] Drag it back up onto the first window's strip before releasing: it returns home and the extra window disappears.
- [ ] Drag a torn-off window's only tab onto another window's strip: it merges at that spot, the empty window closes.
- [ ] Escape mid-drag: a torn-off tab goes back to its place; a window being moved goes back to where it was.
- [ ] Linux/Wayland: reordering works; dragging out and releasing opens a new window (placed by the compositor); a window's only tab doesn't detach.

## Hands-on checklist: agent status (stage 3)

Use real agents where you have them; `SHELL=$PWD/scripts/demo-agents.sh ./target/release/ridge` plays stand-ins (Cmd+T for each next role).

- [ ] Each agent's tab goes spinner → its glyph (a ring for agents without one) → amber dot, on a permission ask and on a finished turn.
- [ ] A shell's failed tab completion (a bell with no agent running) never goes amber.
- [ ] The spinner turns clockwise, about once a second, and follows its tab while the tab is dragged.
- [ ] With two windows, the count in both pills is the total waiting.
- [ ] Cmd+J goes to the agent waiting longest, then cycles; with nothing waiting it does nothing.
- [ ] Click the count (or Cmd+Shift+A): the list shows waiting agents longest first, then working ones. Up/Down, Enter and a click jump, across windows; Esc and a click outside close it; nothing typed reaches the shell.
- [ ] Typing in a waiting tab clears its dot and drops the count.
- [ ] From `target/Ridge.app`: a notification appears only when the waiting tab can't be seen, and clicking it focuses that tab. (2026-12-09: macOS answered "Notifications are not allowed for this application" on this Mac; check System Settings → Notifications → Ridge.)
- [ ] The Dock icon's badge shows the waiting count and clears at zero.
- [ ] `pmset -g assertions | grep -i ridge` shows `PreventUserIdleSystemSleep` while an agent works and for two minutes after, and whenever the cup is pinned; nothing otherwise. (Automatic mode checked 2026-12-09.)
- [ ] CPU with one spinner turning stays under 2% of one core (measured 0.7–0.8% on 2026-12-09).
